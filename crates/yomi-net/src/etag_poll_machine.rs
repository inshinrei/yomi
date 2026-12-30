use alloc::vec::Vec;

use compact_str::CompactString;
use smallvec::SmallVec;

use crate::config::RetryConfig;
use crate::etag::{etag_ok, take_etag};
use crate::etag_poll::{EtagPollError, EtagPollOut, PollApply, PollSpec};
use crate::etag_poll_config::EtagPollConfig;
use crate::machine::NetMachine;
use crate::retry::retry_delay_ms;
use crate::types::{
    FinishKind, HttpCall, HttpMethod, NetFinish, NetOut, RequestBody, RetryLimit, Target,
};

#[derive(Clone, Copy)]
enum Phase {
    Live { req_id: u64 },
    Apply,
    Wait { due_ms: u64 },
}

struct Slot {
    spec: PollSpec,
    target: Target,
    phase: Phase,
    pending_etag: Option<CompactString>,
    stretch: u8,
    attempt: u8,
    sent_conditional: bool,
}

/// Adaptive ETag polls submitted through [`NetMachine`].
///
/// One request is in flight per spec. `If-None-Match` is sent only when an
/// ETag is held. A 304 never produces [`PollApply`].
pub struct EtagPoller {
    config: EtagPollConfig,
    slots: Vec<Slot>,
    online: bool,
    visible: bool,
    paused: bool,
    session_live: bool,
    next_req_id: u64,
}

impl EtagPoller {
    pub fn new(config: EtagPollConfig) -> Self {
        Self {
            config: config.clamped(),
            slots: Vec::new(),
            online: false,
            visible: true,
            paused: false,
            session_live: false,
            next_req_id: 1_000,
        }
    }

    pub fn upsert(
        &mut self,
        mut spec: PollSpec,
        target: Target,
        now_ms: u64,
    ) -> Result<(), EtagPollError> {
        if matches!(&target, Target::Session(path) | Target::Anonymous(path) if path.is_empty()) {
            return Err(EtagPollError::Target);
        }
        spec.interval_ms = spec.interval_ms.clamp(1, self.config.interval_max_ms);
        if let Some(etag) = spec.last_etag.as_deref()
            && !etag_ok(etag, usize::from(self.config.etag_max_bytes))
        {
            return Err(EtagPollError::Target);
        }
        spec.next_due_ms = now_ms;
        if let Some(index) = self.slot_index(spec.key) {
            if matches!(self.slots[index].phase, Phase::Live { .. } | Phase::Apply) {
                return Err(EtagPollError::Duplicate);
            }
            spec.last_etag = self.slots[index].spec.last_etag.clone();
            self.slots[index].spec = spec;
            self.slots[index].target = target;
            self.slots[index].phase = Phase::Wait { due_ms: now_ms };
            return Ok(());
        }
        if self.slots.len() >= usize::from(self.config.max_specs) {
            return Err(EtagPollError::Full);
        }
        self.slots.push(Slot {
            spec,
            target,
            phase: Phase::Wait { due_ms: now_ms },
            pending_etag: None,
            stretch: 0,
            attempt: 0,
            sent_conditional: false,
        });
        Ok(())
    }

    pub fn remove(&mut self, key: u32, net: &mut NetMachine, net_out: &mut NetOut) {
        let Some(index) = self.slot_index(key) else {
            return;
        };
        if let Phase::Live { req_id } = self.slots[index].phase {
            net.cancel(req_id, net_out);
        }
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
        for slot in &self.slots {
            if let Phase::Live { req_id } = slot.phase {
                net.cancel(req_id, net_out);
            }
        }
        self.slots.clear();
    }

    pub fn drive(&mut self, net: &mut NetMachine, now_ms: u64, net_out: &mut NetOut) {
        for index in 0..self.slots.len() {
            self.drive_slot(index, net, now_ms, net_out);
        }
    }

    pub fn on_finish(
        &mut self,
        finish: &NetFinish,
        now_ms: u64,
        jitter_u64: u64,
        out: &mut EtagPollOut,
    ) {
        let Some(index) = self.slots.iter().position(
            |slot| matches!(slot.phase, Phase::Live { req_id } if req_id == finish.req_id),
        ) else {
            return;
        };
        match finish.kind {
            FinishKind::Cancelled => {
                self.slots[index].phase = Phase::Wait {
                    due_ms: self.slots[index].spec.next_due_ms.max(now_ms),
                };
            }
            FinishKind::Ok if finish.status == 304 => {
                if !self.slots[index].sent_conditional {
                    self.fail(index, now_ms, jitter_u64);
                    return;
                }
                self.slots[index].stretch = self.slots[index]
                    .stretch
                    .saturating_add(1)
                    .min(self.config.stretch_shift);
                self.slots[index].attempt = 0;
                self.schedule(index, now_ms);
            }
            FinishKind::Ok => {
                self.slots[index].pending_etag =
                    take_etag(finish.etag.clone(), usize::from(self.config.etag_max_bytes));
                self.slots[index].phase = Phase::Apply;
                self.slots[index].stretch = 0;
                self.slots[index].attempt = 0;
                out.apply.push(PollApply {
                    key: self.slots[index].spec.key,
                    status: finish.status,
                    body: finish.body.clone(),
                    etag: self.slots[index].pending_etag.clone(),
                });
            }
            FinishKind::Http
            | FinishKind::Transport
            | FinishKind::Timeout
            | FinishKind::Offline => self.fail(index, now_ms, jitter_u64),
        }
    }

    /// Adopt the pending ETag after the caller stored the 2xx body.
    pub fn applied(&mut self, key: u32, now_ms: u64) -> Result<(), EtagPollError> {
        let Some(index) = self.slot_index(key) else {
            return Err(EtagPollError::Unknown);
        };
        if !matches!(self.slots[index].phase, Phase::Apply) {
            return Err(EtagPollError::Unknown);
        }
        self.slots[index].spec.last_etag = self.slots[index].pending_etag.take();
        self.schedule(index, now_ms);
        Ok(())
    }

    /// Keep the previous ETag when apply fails, then back off.
    pub fn apply_failed(
        &mut self,
        key: u32,
        now_ms: u64,
        jitter_u64: u64,
    ) -> Result<(), EtagPollError> {
        let Some(index) = self.slot_index(key) else {
            return Err(EtagPollError::Unknown);
        };
        if !matches!(self.slots[index].phase, Phase::Apply) {
            return Err(EtagPollError::Unknown);
        }
        self.slots[index].pending_etag = None;
        self.fail(index, now_ms, jitter_u64);
        Ok(())
    }

    /// Due polls and retry waits. Apply waits and paused specs emit none.
    pub fn next_due_ms(&self) -> Option<u64> {
        self.slots
            .iter()
            .filter_map(|slot| {
                if self.slot_blocked(slot) {
                    return None;
                }
                match slot.phase {
                    Phase::Wait { due_ms } => Some(due_ms),
                    Phase::Live { .. } | Phase::Apply => None,
                }
            })
            .min()
    }

    fn apply_gate(&mut self, now_ms: u64, net: &mut NetMachine, net_out: &mut NetOut) {
        for index in 0..self.slots.len() {
            if self.slot_blocked(&self.slots[index]) {
                if let Phase::Live { req_id } = self.slots[index].phase {
                    net.cancel(req_id, net_out);
                    self.slots[index].spec.next_due_ms = now_ms;
                    self.slots[index].phase = Phase::Wait { due_ms: now_ms };
                }
            } else if let Phase::Wait { due_ms } = self.slots[index].phase
                && due_ms < now_ms
            {
                self.slots[index].phase = Phase::Wait { due_ms: now_ms };
                self.slots[index].spec.next_due_ms = now_ms;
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
            Phase::Wait { .. } | Phase::Live { .. } | Phase::Apply => false,
        };
        if !due {
            return;
        }
        let req_id = self.next_req_id;
        self.next_req_id = self.next_req_id.saturating_add(1);
        let mut headers = SmallVec::new();
        let sent_conditional = if let Some(etag) = self.slots[index].spec.last_etag.as_ref() {
            headers.push((CompactString::from("If-None-Match"), etag.clone()));
            true
        } else {
            false
        };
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
            self.fail(index, now_ms, 0);
            return;
        }
        if net_out
            .finish
            .iter()
            .any(|finish| finish.req_id == req_id && finish.kind == FinishKind::Offline)
        {
            self.fail(index, now_ms, 0);
            return;
        }
        self.slots[index].sent_conditional = sent_conditional;
        self.slots[index].phase = Phase::Live { req_id };
    }

    fn schedule(&mut self, index: usize, now_ms: u64) {
        let wait = stretched_ms(
            self.slots[index].spec.interval_ms,
            self.slots[index].stretch,
        );
        let due = now_ms.saturating_add(u64::from(wait));
        self.slots[index].spec.next_due_ms = due;
        self.slots[index].phase = Phase::Wait { due_ms: due };
    }

    fn fail(&mut self, index: usize, now_ms: u64, jitter_u64: u64) {
        let delay = retry_delay_ms(
            RetryConfig {
                extra_tries: 0,
                base_delay_ms: self.config.backoff_base_ms,
                max_delay_ms: self.config.backoff_max_ms,
                health_trip: 1,
                timeout_ms: self.config.timeout_ms,
                hold_cap: 1,
            },
            self.slots[index].attempt,
            jitter_u64,
        );
        self.slots[index].attempt = self.slots[index].attempt.saturating_add(1);
        let due = now_ms.saturating_add(u64::from(delay));
        self.slots[index].spec.next_due_ms = due;
        self.slots[index].phase = Phase::Wait { due_ms: due };
    }

    fn slot_blocked(&self, slot: &Slot) -> bool {
        !self.online
            || self.paused
            || !self.session_live
            || (slot.spec.pause_when_hidden && !self.visible)
    }

    fn slot_index(&self, key: u32) -> Option<usize> {
        self.slots.iter().position(|slot| slot.spec.key == key)
    }
}

fn stretched_ms(interval_ms: u32, stretch: u8) -> u32 {
    interval_ms.saturating_mul(1u32 << u32::from(stretch))
}
