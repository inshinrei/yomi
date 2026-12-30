use alloc::vec::Vec;

use compact_str::CompactString;
use smallvec::SmallVec;

use crate::machine::NetMachine;
use crate::types::{
    FinishKind, HttpCall, HttpMethod, NetFinish, NetOut, RequestBody, RetryLimit, Target,
};

/// Default ETag cap. Longer values are dropped on the success finish.
pub const ETAG_MAX_BYTES: usize = 128;

/// Visible ASCII, no CTL, length in `1..=max_bytes`.
pub(crate) fn etag_ok(etag: &str, max_bytes: usize) -> bool {
    let len = etag.len();
    len > 0 && len <= max_bytes && etag.bytes().all(|byte| (0x20..0x7f).contains(&byte))
}

/// Adaptive poll descriptor.
///
/// Adaptive rule: each consecutive 304 doubles the wait from `interval_ms`,
/// capped by [`EtagPollConfig::interval_max_ms`]. A 2xx resets the wait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollSpec {
    pub key: u32,
    pub interval_ms: u32,
    pub pause_when_hidden: bool,
    pub last_etag: Option<CompactString>,
}

/// Clamped adaptive-poll knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EtagPollConfig {
    pub max_specs: u8,
    pub stretch_shift: u8,
    pub interval_max_ms: u32,
    pub timeout_ms: u32,
}

impl EtagPollConfig {
    pub const DEFAULT: Self = Self {
        max_specs: 16,
        stretch_shift: 3,
        interval_max_ms: 300_000,
        timeout_ms: 30_000,
    };

    pub(crate) fn clamped(self) -> Self {
        Self {
            max_specs: self.max_specs.clamp(1, 64),
            stretch_shift: self.stretch_shift.clamp(0, 6),
            interval_max_ms: self.interval_max_ms.clamp(1, 3_600_000),
            timeout_ms: self.timeout_ms.clamp(1, 120_000),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EtagPollError {
    Full,
    Duplicate,
    Target,
}

#[derive(Clone, Copy)]
enum Phase {
    Live { req_id: u64 },
    Wait { due_ms: u64 },
}

struct Slot {
    spec: PollSpec,
    target: Target,
    phase: Phase,
    req_id: u64,
    stretch: u8,
    fail_ms: u32,
}

/// Adaptive ETag polls submitted through [`NetMachine`].
///
/// One request is in flight per spec. `If-None-Match` is sent only when an
/// ETag is held. A 304 never calls the apply closure.
///
/// Each live spec owns one `req_id` in `[req_id_base, req_id_base + max_specs)`.
/// Callers that share a [`NetMachine`] must keep other request ids outside that
/// range.
pub struct EtagPoller {
    config: EtagPollConfig,
    slots: Vec<Slot>,
    online: bool,
    visible: bool,
    paused: bool,
    session_live: bool,
    req_id_base: u64,
}

impl EtagPoller {
    pub fn new(config: EtagPollConfig, req_id_base: u64) -> Self {
        Self {
            config: config.clamped(),
            slots: Vec::new(),
            online: false,
            visible: true,
            paused: false,
            session_live: false,
            req_id_base,
        }
    }

    pub fn add(
        &mut self,
        mut spec: PollSpec,
        target: Target,
        now_ms: u64,
    ) -> Result<(), EtagPollError> {
        if matches!(&target, Target::Session(path) | Target::Anonymous(path) if path.is_empty()) {
            return Err(EtagPollError::Target);
        }
        if self.slot_index(spec.key).is_some() {
            return Err(EtagPollError::Duplicate);
        }
        if self.slots.len() >= usize::from(self.config.max_specs) {
            return Err(EtagPollError::Full);
        }
        spec.interval_ms = spec.interval_ms.clamp(1, self.config.interval_max_ms);
        if let Some(etag) = spec.last_etag.as_deref()
            && !etag_ok(etag, ETAG_MAX_BYTES)
        {
            return Err(EtagPollError::Target);
        }
        let Some(req_id) = self.alloc_req_id() else {
            return Err(EtagPollError::Full);
        };
        self.slots.push(Slot {
            spec,
            target,
            phase: Phase::Wait { due_ms: now_ms },
            req_id,
            stretch: 0,
            fail_ms: 0,
        });
        Ok(())
    }

    pub fn remove(&mut self, key: u32, net: &mut NetMachine, net_out: &mut NetOut) {
        let Some(index) = self.slot_index(key) else {
            return;
        };
        self.cancel_live(index, net, net_out);
        self.slots.swap_remove(index);
    }

    pub fn spec(&self, key: u32) -> Option<&PollSpec> {
        self.slot_index(key).map(|index| &self.slots[index].spec)
    }

    pub fn set_online(
        &mut self,
        online: bool,
        now_ms: u64,
        net: &mut NetMachine,
        net_out: &mut NetOut,
    ) {
        self.online = online;
        self.apply_gate(now_ms, net, net_out);
    }

    pub fn set_visible(
        &mut self,
        visible: bool,
        now_ms: u64,
        net: &mut NetMachine,
        net_out: &mut NetOut,
    ) {
        self.visible = visible;
        self.apply_gate(now_ms, net, net_out);
    }

    /// Pause for the iOS suspend barrier.
    pub fn set_paused(
        &mut self,
        paused: bool,
        now_ms: u64,
        net: &mut NetMachine,
        net_out: &mut NetOut,
    ) {
        self.paused = paused;
        self.apply_gate(now_ms, net, net_out);
    }

    pub fn set_session_live(
        &mut self,
        live: bool,
        now_ms: u64,
        net: &mut NetMachine,
        net_out: &mut NetOut,
    ) {
        self.session_live = live;
        self.apply_gate(now_ms, net, net_out);
    }

    pub fn reset_session(&mut self, net: &mut NetMachine, net_out: &mut NetOut) {
        self.session_live = false;
        for index in 0..self.slots.len() {
            self.cancel_live(index, net, net_out);
        }
        self.slots.clear();
    }

    pub fn drive(&mut self, net: &mut NetMachine, now_ms: u64, net_out: &mut NetOut) {
        for index in 0..self.slots.len() {
            self.drive_slot(index, net, now_ms, net_out);
        }
    }

    /// Apply a matching finish. Returns whether the finish belonged to this poller.
    ///
    /// The apply closure runs only for 2xx. A successful apply adopts the ETag
    /// and resets backoff. A 304 skips apply.
    pub fn on_finish<E, F>(&mut self, finish: &NetFinish, now_ms: u64, apply: F) -> Result<bool, E>
    where
        F: FnOnce(u32, u16, &[u8]) -> Result<(), E>,
    {
        let Some(index) = self.slots.iter().position(
            |slot| matches!(slot.phase, Phase::Live { req_id } if req_id == finish.req_id),
        ) else {
            return Ok(false);
        };
        match finish.kind {
            FinishKind::Cancelled => self.fail(index, now_ms),
            FinishKind::Ok if finish.status == 304 => {
                if self.slots[index].spec.last_etag.is_none() {
                    self.fail(index, now_ms);
                    return Ok(true);
                }
                self.slots[index].stretch = self.slots[index]
                    .stretch
                    .saturating_add(1)
                    .min(self.config.stretch_shift);
                self.slots[index].fail_ms = 0;
                self.schedule(index, now_ms);
            }
            FinishKind::Ok if (200..300).contains(&finish.status) => {
                if let Err(err) = apply(self.slots[index].spec.key, finish.status, &finish.body) {
                    self.fail(index, now_ms);
                    return Err(err);
                }
                self.slots[index].spec.last_etag = finish.etag.clone();
                self.slots[index].stretch = 0;
                self.slots[index].fail_ms = 0;
                self.schedule(index, now_ms);
            }
            FinishKind::Ok
            | FinishKind::Http
            | FinishKind::Transport
            | FinishKind::Timeout
            | FinishKind::Offline => self.fail(index, now_ms),
        }
        Ok(true)
    }

    /// Due polls and retry waits. Paused specs emit none.
    pub fn next_due_ms(&self) -> Option<u64> {
        self.slots
            .iter()
            .filter_map(|slot| {
                if self.slot_blocked(slot) {
                    return None;
                }
                match slot.phase {
                    Phase::Wait { due_ms } => Some(due_ms),
                    Phase::Live { .. } => None,
                }
            })
            .min()
    }

    fn apply_gate(&mut self, now_ms: u64, net: &mut NetMachine, net_out: &mut NetOut) {
        for index in 0..self.slots.len() {
            if self.slot_blocked(&self.slots[index]) {
                if matches!(self.slots[index].phase, Phase::Live { .. }) {
                    self.cancel_live(index, net, net_out);
                    self.slots[index].phase = Phase::Wait { due_ms: now_ms };
                }
            } else if let Phase::Wait { due_ms } = self.slots[index].phase
                && due_ms < now_ms
            {
                self.slots[index].phase = Phase::Wait { due_ms: now_ms };
            }
        }
    }

    fn drive_slot(
        &mut self,
        index: usize,
        net: &mut NetMachine,
        now_ms: u64,
        net_out: &mut NetOut,
    ) {
        if self.slot_blocked(&self.slots[index]) {
            return;
        }
        let due = match self.slots[index].phase {
            Phase::Wait { due_ms } if due_ms <= now_ms => true,
            Phase::Wait { .. } | Phase::Live { .. } => false,
        };
        if !due {
            return;
        }
        let req_id = self.slots[index].req_id;
        let mut headers = SmallVec::new();
        if let Some(etag) = self.slots[index].spec.last_etag.as_ref() {
            headers.push((CompactString::from("If-None-Match"), etag.clone()));
        }
        let call = HttpCall {
            req_id,
            method: HttpMethod::Get,
            target: self.slots[index].target.clone(),
            headers,
            body: RequestBody::Bytes(Vec::new()),
            timeout_ms: self.config.timeout_ms,
            retry: RetryLimit::MethodDefault,
        };
        if net.submit(call, now_ms, net_out).is_err() {
            self.fail(index, now_ms);
            return;
        }
        if net_out
            .finish
            .iter()
            .any(|finish| finish.req_id == req_id && finish.kind == FinishKind::Offline)
        {
            self.fail(index, now_ms);
            return;
        }
        self.slots[index].phase = Phase::Live { req_id };
    }

    fn schedule(&mut self, index: usize, now_ms: u64) {
        let wait = stretched_ms(
            self.slots[index].spec.interval_ms,
            self.slots[index].stretch,
            self.config.interval_max_ms,
        );
        self.slots[index].phase = Phase::Wait {
            due_ms: now_ms.saturating_add(u64::from(wait)),
        };
    }

    fn fail(&mut self, index: usize, now_ms: u64) {
        let interval = self.slots[index].spec.interval_ms;
        self.slots[index].fail_ms = if self.slots[index].fail_ms == 0 {
            interval
        } else {
            self.slots[index]
                .fail_ms
                .saturating_mul(2)
                .min(self.config.interval_max_ms)
        };
        self.slots[index].phase = Phase::Wait {
            due_ms: now_ms.saturating_add(u64::from(self.slots[index].fail_ms)),
        };
    }

    fn cancel_live(&mut self, index: usize, net: &mut NetMachine, net_out: &mut NetOut) {
        if !matches!(self.slots[index].phase, Phase::Live { .. }) {
            return;
        }
        let req_id = self.slots[index].req_id;
        net.cancel(req_id, net_out);
        net_out
            .finish
            .retain(|finish| !(finish.req_id == req_id && finish.kind == FinishKind::Cancelled));
        self.slots[index].phase = Phase::Wait { due_ms: 0 };
    }

    fn alloc_req_id(&self) -> Option<u64> {
        let end = self
            .req_id_base
            .saturating_add(u64::from(self.config.max_specs));
        (self.req_id_base..end).find(|id| self.slots.iter().all(|slot| slot.req_id != *id))
    }

    fn slot_blocked(&self, slot: &Slot) -> bool {
        if !self.online || self.paused || (slot.spec.pause_when_hidden && !self.visible) {
            return true;
        }
        matches!(slot.target, Target::Session(_)) && !self.session_live
    }

    fn slot_index(&self, key: u32) -> Option<usize> {
        self.slots.iter().position(|slot| slot.spec.key == key)
    }
}

fn stretched_ms(interval_ms: u32, stretch: u8, cap_ms: u32) -> u32 {
    interval_ms
        .saturating_mul(1u32 << u32::from(stretch))
        .min(cap_ms)
}
