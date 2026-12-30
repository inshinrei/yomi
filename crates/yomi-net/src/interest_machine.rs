use alloc::vec::Vec;

use yomi_id::EntityKey;
use yomi_prim::CancelGen;

use crate::config::RetryConfig;
use crate::interest::{InterestBatch, InterestError, InterestOut};
use crate::interest_config::InterestConfig;
use crate::retry::retry_delay_ms;
use crate::types::NetAbort;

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
    renew_at_ms: u64,
}

struct KindSlot {
    kind: u16,
    ttl_ms: u32,
    keys: Vec<HeldKey>,
    flight: Flight,
    sent: Vec<EntityKey>,
    cancel: CancelGen,
    attempt: u8,
}

/// Session-memory TTL interest table. Keys are local [`EntityKey`]s.
///
/// The caller sets the keys currently in view for a declared kind. New keys
/// subscribe, keys that leave stop renewing. Encoding stays at the codec edge.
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

    pub fn declare_kind(&mut self, kind: u16, ttl_ms: u32) -> Result<(), InterestError> {
        if self.kinds.iter().any(|slot| slot.kind == kind) {
            return Err(InterestError::Kind);
        }
        if self.kinds.len() >= usize::from(self.config.max_kinds) {
            return Err(InterestError::Full);
        }
        self.kinds.push(KindSlot {
            kind,
            ttl_ms,
            keys: Vec::new(),
            flight: Flight::Idle,
            sent: Vec::new(),
            cancel: CancelGen::default(),
            attempt: 0,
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
        if keys.iter().any(|key| key.kind.0 != kind) {
            return Err(InterestError::Kind);
        }
        let kept = self.kinds[index]
            .keys
            .iter()
            .filter(|held| keys.contains(&held.key))
            .count();
        let added = keys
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
            .retain(|held| keys.contains(&held.key));
        for key in keys {
            if self.kinds[index].keys.iter().any(|held| held.key == *key) {
                continue;
            }
            self.kinds[index].keys.push(HeldKey {
                key: *key,
                renew_at_ms: 0,
            });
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
            slot.attempt = 0;
            slot.flight = Flight::Idle;
        }
    }

    pub fn on_reply(
        &mut self,
        req_id: u64,
        cancel_gen: CancelGen,
        ok: bool,
        now_ms: u64,
        jitter_u64: u64,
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
            self.fail(index, now_ms, jitter_u64);
        }
        self.drive_kind(index, now_ms, out);
    }

    pub fn tick(&mut self, now_ms: u64, jitter_u64: u64, out: &mut InterestOut) {
        if self.blocked() {
            return;
        }
        for index in 0..self.kinds.len() {
            if let Flight::Live { deadline_ms, .. } = self.kinds[index].flight
                && deadline_ms <= now_ms
            {
                abort_flight(&mut self.kinds[index], out);
                self.fail(index, now_ms, jitter_u64);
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
                Flight::Idle => slot
                    .keys
                    .iter()
                    .filter(|held| slot.ttl_ms > 0 || held.renew_at_ms == 0)
                    .map(|held| held.renew_at_ms)
                    .min(),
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
        let ttl_ms = self.kinds[index].ttl_ms;
        let sent = core::mem::take(&mut self.kinds[index].sent);
        for key in sent {
            if let Some(held) = self.kinds[index]
                .keys
                .iter_mut()
                .find(|held| held.key == key)
            {
                held.renew_at_ms = if ttl_ms == 0 {
                    u64::MAX
                } else {
                    now_ms.saturating_add(u64::from(renew_after_ms(ttl_ms)))
                };
            }
        }
        self.kinds[index].attempt = 0;
        self.kinds[index].flight = Flight::Idle;
    }

    fn fail(&mut self, index: usize, now_ms: u64, jitter_u64: u64) {
        self.kinds[index].sent.clear();
        let delay = retry_delay_ms(
            RetryConfig {
                extra_tries: 0,
                base_delay_ms: self.config.backoff_base_ms,
                max_delay_ms: self.config.backoff_max_ms,
                health_trip: 1,
                timeout_ms: self.config.timeout_ms,
                hold_cap: 1,
            },
            self.kinds[index].attempt,
            jitter_u64,
        );
        self.kinds[index].attempt = self.kinds[index].attempt.saturating_add(1);
        self.kinds[index].flight = Flight::Retry {
            due_ms: now_ms.saturating_add(u64::from(delay)),
        };
    }

    fn kind_index(&self, kind: u16) -> Option<usize> {
        self.kinds.iter().position(|slot| slot.kind == kind)
    }

    fn key_count(&self) -> usize {
        self.kinds.iter().map(|slot| slot.keys.len()).sum()
    }
}

fn due_keys(slot: &KindSlot, now_ms: u64, batch: u8) -> Vec<EntityKey> {
    slot.keys
        .iter()
        .filter(|held| held.renew_at_ms <= now_ms && (slot.ttl_ms > 0 || held.renew_at_ms == 0))
        .map(|held| held.key)
        .take(usize::from(batch))
        .collect()
}

/// Renew at 80% of TTL so the subscription is refreshed before it expires.
fn renew_after_ms(ttl_ms: u32) -> u32 {
    ttl_ms.saturating_mul(4) / 5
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
