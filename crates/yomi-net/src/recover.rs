use crate::types::{AuthRecover, RecoverKind, RecoverResult};

#[derive(Clone, Copy)]
struct Live {
    recover_id: u64,
    deadline_ms: u64,
}

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Pending(RecoverKind),
    Live(Live),
}

pub(crate) struct Recovery {
    phase: Phase,
    burst: u32,
    last_ok: bool,
    next_id: u64,
    timeout_ms: u32,
}

impl Recovery {
    pub(crate) fn new(timeout_ms: u32) -> Self {
        Self {
            phase: Phase::Idle,
            burst: 0,
            last_ok: false,
            next_id: 1,
            timeout_ms,
        }
    }

    pub(crate) fn holding(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    pub(crate) fn burst(&self) -> u32 {
        self.burst
    }

    pub(crate) fn last_ok(&self) -> bool {
        self.last_ok
    }

    pub(crate) fn deadline_ms(&self) -> Option<u64> {
        match self.phase {
            Phase::Live(live) => Some(live.deadline_ms),
            Phase::Idle | Phase::Pending(_) => None,
        }
    }

    pub(crate) fn request(
        &mut self,
        kind: RecoverKind,
        now_ms: u64,
        can_send: bool,
    ) -> Option<AuthRecover> {
        if !matches!(self.phase, Phase::Idle) {
            return None;
        }
        if can_send {
            Some(self.go_live(kind, now_ms))
        } else {
            self.phase = Phase::Pending(kind);
            None
        }
    }

    pub(crate) fn arm(&mut self, now_ms: u64, can_send: bool) -> Option<AuthRecover> {
        let Phase::Pending(kind) = self.phase else {
            return None;
        };
        if !can_send {
            return None;
        }
        Some(self.go_live(kind, now_ms))
    }

    pub(crate) fn on_result(&mut self, result: RecoverResult) -> Option<bool> {
        let Phase::Live(live) = self.phase else {
            return None;
        };
        if result.recover_id != live.recover_id {
            return None;
        }
        self.phase = Phase::Idle;
        self.burst = self.burst.saturating_add(1);
        self.last_ok = result.ok;
        Some(result.ok)
    }

    pub(crate) fn expire(&mut self, now_ms: u64) -> bool {
        let Phase::Live(live) = self.phase else {
            return false;
        };
        if live.deadline_ms > now_ms {
            return false;
        }
        self.phase = Phase::Idle;
        self.burst = self.burst.saturating_add(1);
        self.last_ok = false;
        true
    }

    pub(crate) fn clear(&mut self) {
        self.phase = Phase::Idle;
    }

    fn go_live(&mut self, kind: RecoverKind, now_ms: u64) -> AuthRecover {
        let recover_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.phase = Phase::Live(Live {
            recover_id,
            deadline_ms: now_ms.saturating_add(u64::from(self.timeout_ms)),
        });
        AuthRecover { recover_id, kind }
    }
}
