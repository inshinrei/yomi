use crate::types::{AuthRecover, RecoverKind, RecoverResult};

#[derive(Clone, Copy)]
struct Live {
    recover_id: u64,
    deadline_ms: u64,
}

pub(crate) struct Recovery {
    live: Option<Live>,
    burst: u32,
    last_ok: bool,
    next_id: u64,
    timeout_ms: u32,
}

impl Recovery {
    pub(crate) fn new(timeout_ms: u32) -> Self {
        Self {
            live: None,
            burst: 0,
            last_ok: false,
            next_id: 1,
            timeout_ms,
        }
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.live.is_some()
    }

    pub(crate) fn burst(&self) -> u32 {
        self.burst
    }

    pub(crate) fn last_ok(&self) -> bool {
        self.last_ok
    }

    pub(crate) fn deadline_ms(&self) -> Option<u64> {
        self.live.map(|live| live.deadline_ms)
    }

    pub(crate) fn start(&mut self, kind: RecoverKind, now_ms: u64) -> Option<AuthRecover> {
        if self.live.is_some() {
            return None;
        }
        let recover_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.live = Some(Live {
            recover_id,
            deadline_ms: now_ms.saturating_add(u64::from(self.timeout_ms)),
        });
        Some(AuthRecover { recover_id, kind })
    }

    pub(crate) fn on_result(&mut self, result: RecoverResult) -> Option<bool> {
        let live = self.live?;
        if result.recover_id != live.recover_id {
            return None;
        }
        self.live = None;
        self.burst = self.burst.saturating_add(1);
        self.last_ok = result.ok;
        Some(result.ok)
    }

    pub(crate) fn expire(&mut self, now_ms: u64) -> bool {
        let Some(live) = self.live else {
            return false;
        };
        if live.deadline_ms > now_ms {
            return false;
        }
        self.live = None;
        self.burst = self.burst.saturating_add(1);
        self.last_ok = false;
        true
    }

    pub(crate) fn clear(&mut self) {
        self.live = None;
    }
}
