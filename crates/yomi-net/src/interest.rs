use alloc::vec::Vec;

use yomi_id::EntityKey;
use yomi_prim::CancelGen;

use crate::stream_gap::step_backoff;
use crate::types::NetAbort;

/// App-declared interest lifetime. Renewing TTLs are clamped on declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterestTtl {
    Renew { ttl_ms: u32 },
    Once,
}

/// Clamped InterestSet caps. Kinds and TTLs stay app-declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterestConfig {
    pub max_kinds: u8,
    pub max_keys: u16,
    pub batch_keys: u8,
    pub timeout_ms: u32,
    pub backoff_base_ms: u32,
    pub backoff_max_ms: u32,
}

impl InterestConfig {
    pub const DEFAULT: Self = Self {
        max_kinds: 8,
        max_keys: 256,
        batch_keys: 32,
        timeout_ms: 30_000,
        backoff_base_ms: 1_000,
        backoff_max_ms: 8_000,
    };

    pub(crate) fn clamped(self) -> Self {
        let backoff_base_ms = self.backoff_base_ms.clamp(1, 60_000);
        Self {
            max_kinds: self.max_kinds.clamp(1, 32),
            max_keys: self.max_keys.clamp(1, 1_024),
            batch_keys: self.batch_keys.clamp(1, 64),
            timeout_ms: self.timeout_ms.clamp(1, 120_000),
            backoff_base_ms,
            backoff_max_ms: self.backoff_max_ms.clamp(1, 60_000).max(backoff_base_ms),
        }
    }
}

/// One subscribe or renew batch. The codec edge encodes `(kind, keys)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterestBatch {
    pub kind: u16,
    pub keys: Vec<EntityKey>,
    pub req_id: u64,
    pub cancel_gen: CancelGen,
    pub timeout_ms: u32,
}

/// Collected InterestSet output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InterestOut {
    pub subscribe: Vec<InterestBatch>,
    pub abort: Vec<NetAbort>,
}

impl InterestOut {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.subscribe.clear();
        self.abort.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterestError {
    Full,
    Unknown,
    Kind,
}

const MIN_RENEW_TTL_MS: u32 = 1_000;
const MAX_RENEW_TTL_MS: u32 = 3_600_000;

#[derive(Clone, Copy)]
enum Flight {
    Idle,
    Live {
        req_id: u64,
        cancel_gen: CancelGen,
        deadline_ms: u64,
    },
    Retry {
        due_ms: u64,
    },
}

struct HeldKey {
    key: EntityKey,
    renew_at_ms: Option<u64>,
}

struct KindSlot {
    kind: u16,
    ttl: InterestTtl,
    keys: Vec<HeldKey>,
    flight: Flight,
    sent: Vec<EntityKey>,
    cancel: CancelGen,
    backoff_ms: u32,
}

/// Session-memory TTL interest table. Keys are local [`EntityKey`]s.
///
/// Interest kind is independent of [`yomi_id::EntityKind`]. The caller sets
/// the keys currently in view. Encoding stays at the codec edge.
pub struct InterestSet {
    config: InterestConfig,
    kinds: Vec<KindSlot>,
    online: bool,
    visible: bool,
    paused: bool,
    session_live: bool,
    next_req_id: u64,
}

impl InterestSet {
    pub fn new(config: InterestConfig) -> Self {
        Self {
            config: config.clamped(),
            kinds: Vec::new(),
            online: false,
            visible: true,
            paused: false,
            session_live: false,
            next_req_id: 1,
        }
    }

    pub fn declare_kind(&mut self, kind: u16, ttl: InterestTtl) -> Result<(), InterestError> {
        if self.kinds.iter().any(|slot| slot.kind == kind) {
            return Err(InterestError::Kind);
        }
        if self.kinds.len() >= usize::from(self.config.max_kinds) {
            return Err(InterestError::Full);
        }
        let ttl = match ttl {
            InterestTtl::Once => InterestTtl::Once,
            InterestTtl::Renew { ttl_ms } => InterestTtl::Renew {
                ttl_ms: ttl_ms.clamp(MIN_RENEW_TTL_MS, MAX_RENEW_TTL_MS),
            },
        };
        self.kinds.push(KindSlot {
            kind,
            ttl,
            keys: Vec::new(),
            flight: Flight::Idle,
            sent: Vec::new(),
            cancel: CancelGen::default(),
            backoff_ms: 0,
        });
        Ok(())
    }

    /// Replace the keys currently in view for `kind`.
    pub fn set_view(
        &mut self,
        kind: u16,
        keys: &[EntityKey],
        now_ms: u64,
        out: &mut InterestOut,
    ) -> Result<(), InterestError> {
        let Some(index) = self.kind_index(kind) else {
            return Err(InterestError::Unknown);
        };
        let distinct = distinct_keys(keys);
        let kept = self.kinds[index]
            .keys
            .iter()
            .filter(|held| distinct.contains(&held.key))
            .count();
        let added = distinct
            .iter()
            .filter(|key| !self.kinds[index].keys.iter().any(|held| held.key == **key))
            .count();
        let others = self
            .key_count()
            .saturating_sub(self.kinds[index].keys.len());
        if others.saturating_add(kept).saturating_add(added) > usize::from(self.config.max_keys) {
            return Err(InterestError::Full);
        }
        self.kinds[index]
            .keys
            .retain(|held| distinct.contains(&held.key));
        for key in distinct {
            if self.kinds[index].keys.iter().any(|held| held.key == key) {
                continue;
            }
            self.kinds[index].keys.push(HeldKey {
                key,
                renew_at_ms: Some(0),
            });
        }
        if self.kinds[index].keys.is_empty() {
            abort_flight(&mut self.kinds[index], out);
            self.kinds[index].flight = Flight::Idle;
            self.kinds[index].backoff_ms = 0;
            return Ok(());
        }
        self.drive_kind(index, now_ms, out);
        Ok(())
    }

    pub fn set_online(&mut self, online: bool, now_ms: u64, out: &mut InterestOut) {
        self.online = online;
        self.apply_gate(now_ms, out);
    }

    pub fn set_visible(&mut self, visible: bool, now_ms: u64, out: &mut InterestOut) {
        self.visible = visible;
        self.apply_gate(now_ms, out);
    }

    /// Pause for the iOS suspend barrier.
    pub fn set_paused(&mut self, paused: bool, now_ms: u64, out: &mut InterestOut) {
        self.paused = paused;
        self.apply_gate(now_ms, out);
    }

    pub fn set_session_live(&mut self, live: bool, now_ms: u64, out: &mut InterestOut) {
        self.session_live = live;
        self.apply_gate(now_ms, out);
    }

    pub fn reset_session(&mut self, out: &mut InterestOut) {
        self.session_live = false;
        for slot in &mut self.kinds {
            abort_flight(slot, out);
            slot.keys.clear();
            slot.sent.clear();
            slot.backoff_ms = 0;
            slot.flight = Flight::Idle;
        }
    }

    pub fn on_reply(
        &mut self,
        req_id: u64,
        cancel_gen: CancelGen,
        ok: bool,
        now_ms: u64,
        out: &mut InterestOut,
    ) {
        let Some(index) = self.kinds.iter().position(|slot| {
            matches!(
                slot.flight,
                Flight::Live {
                    req_id: live,
                    cancel_gen: live_gen,
                    ..
                } if live == req_id && cancel_gen.is_current(live_gen)
            )
        }) else {
            return;
        };
        if ok {
            self.accept(index, now_ms);
        } else {
            self.fail(index, now_ms);
        }
        self.drive_kind(index, now_ms, out);
    }

    pub fn tick(&mut self, now_ms: u64, out: &mut InterestOut) {
        if self.blocked() {
            return;
        }
        for index in 0..self.kinds.len() {
            if let Flight::Live { deadline_ms, .. } = self.kinds[index].flight
                && deadline_ms <= now_ms
            {
                abort_flight(&mut self.kinds[index], out);
                self.fail(index, now_ms);
            }
            self.drive_kind(index, now_ms, out);
        }
    }

    /// Inflight deadline, retry, or renew time. Paused or empty emits none.
    pub fn next_due_ms(&self) -> Option<u64> {
        if self.blocked() {
            return None;
        }
        self.kinds
            .iter()
            .filter_map(|slot| match slot.flight {
                Flight::Live { deadline_ms, .. } => Some(deadline_ms),
                Flight::Retry { due_ms } => Some(due_ms),
                Flight::Idle => slot.keys.iter().filter_map(|held| held.renew_at_ms).min(),
            })
            .min()
    }

    fn blocked(&self) -> bool {
        !self.online || !self.visible || self.paused || !self.session_live
    }

    fn apply_gate(&mut self, now_ms: u64, out: &mut InterestOut) {
        if self.blocked() {
            for slot in &mut self.kinds {
                abort_flight(slot, out);
                if matches!(slot.flight, Flight::Retry { .. }) {
                    slot.flight = Flight::Idle;
                }
            }
            return;
        }
        for index in 0..self.kinds.len() {
            self.drive_kind(index, now_ms, out);
        }
    }

    fn drive_kind(&mut self, index: usize, now_ms: u64, out: &mut InterestOut) {
        if self.blocked() {
            return;
        }
        match self.kinds[index].flight {
            Flight::Live { .. } => return,
            Flight::Retry { due_ms } if due_ms > now_ms => return,
            Flight::Idle | Flight::Retry { .. } => {}
        }
        let due = due_keys(&self.kinds[index], now_ms, self.config.batch_keys);
        if due.is_empty() {
            self.kinds[index].flight = Flight::Idle;
            return;
        }
        let req_id = self.next_req_id;
        self.next_req_id = self.next_req_id.saturating_add(1);
        let cancel_gen = self.kinds[index].cancel.next();
        let timeout_ms = self.config.timeout_ms;
        self.kinds[index].sent = due.clone();
        out.subscribe.push(InterestBatch {
            kind: self.kinds[index].kind,
            keys: due,
            req_id,
            cancel_gen,
            timeout_ms,
        });
        self.kinds[index].flight = Flight::Live {
            req_id,
            cancel_gen,
            deadline_ms: now_ms.saturating_add(u64::from(timeout_ms)),
        };
    }

    fn accept(&mut self, index: usize, now_ms: u64) {
        let ttl = self.kinds[index].ttl;
        let sent = core::mem::take(&mut self.kinds[index].sent);
        for key in sent {
            if let Some(held) = self.kinds[index]
                .keys
                .iter_mut()
                .find(|held| held.key == key)
            {
                held.renew_at_ms = match ttl {
                    InterestTtl::Once => None,
                    InterestTtl::Renew { ttl_ms } => {
                        Some(now_ms.saturating_add(renew_after_ms(ttl_ms)))
                    }
                };
            }
        }
        self.kinds[index].backoff_ms = 0;
        self.kinds[index].flight = Flight::Idle;
    }

    fn fail(&mut self, index: usize, now_ms: u64) {
        self.kinds[index].sent.clear();
        self.kinds[index].backoff_ms = step_backoff(
            self.kinds[index].backoff_ms,
            self.config.backoff_base_ms,
            self.config.backoff_max_ms,
        );
        self.kinds[index].flight = Flight::Retry {
            due_ms: now_ms.saturating_add(u64::from(self.kinds[index].backoff_ms)),
        };
    }

    fn kind_index(&self, kind: u16) -> Option<usize> {
        self.kinds.iter().position(|slot| slot.kind == kind)
    }

    fn key_count(&self) -> usize {
        self.kinds.iter().map(|slot| slot.keys.len()).sum()
    }
}

fn distinct_keys(keys: &[EntityKey]) -> Vec<EntityKey> {
    let mut distinct = Vec::new();
    for key in keys {
        if !distinct.contains(key) {
            distinct.push(*key);
        }
    }
    distinct
}

fn due_keys(slot: &KindSlot, now_ms: u64, batch: u8) -> Vec<EntityKey> {
    slot.keys
        .iter()
        .filter(|held| held.renew_at_ms.is_some_and(|due| due <= now_ms))
        .map(|held| held.key)
        .take(usize::from(batch))
        .collect()
}

/// Renew at 80% of TTL so the subscription is refreshed before it expires.
fn renew_after_ms(ttl_ms: u32) -> u64 {
    u64::from(ttl_ms).saturating_mul(4) / 5
}

fn abort_flight(slot: &mut KindSlot, out: &mut InterestOut) {
    if let Flight::Live {
        req_id, cancel_gen, ..
    } = slot.flight
    {
        out.abort.push(NetAbort { req_id, cancel_gen });
        slot.cancel.next();
        slot.sent.clear();
        slot.flight = Flight::Idle;
    }
}
