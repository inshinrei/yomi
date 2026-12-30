use crate::types::{AuthClass, AuthRecover, RecoverKind, RecoverResult, SessionGen};

#[derive(Clone, Copy)]
struct Live {
    recover_id: u64,
    session_gen: SessionGen,
    deadline_ms: u64,
}

pub(crate) struct Recovery {
    live: Option<Live>,
    epoch: u32,
    next_id: u64,
    timeout_ms: u32,
}

pub(crate) enum RecoverHit {
    None,
    Ok,
    Fail,
}

impl Recovery {
    pub(crate) fn new(timeout_ms: u32) -> Self {
        Self {
            live: None,
            epoch: 0,
            next_id: 1,
            timeout_ms,
        }
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.live.is_some()
    }

    pub(crate) fn epoch(&self) -> u32 {
        self.epoch
    }

    pub(crate) fn deadline_ms(&self) -> Option<u64> {
        self.live.map(|live| live.deadline_ms)
    }

    pub(crate) fn start(
        &mut self,
        class: AuthClass,
        session_gen: SessionGen,
        now_ms: u64,
    ) -> Option<AuthRecover> {
        if self.live.is_some() {
            return None;
        }
        let kind = match class {
            AuthClass::RefreshCredentials => RecoverKind::Refresh,
            AuthClass::RestartSession => RecoverKind::Restart,
            AuthClass::NotAuth | AuthClass::RequiresUser => return None,
        };
        let recover_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.live = Some(Live {
            recover_id,
            session_gen,
            deadline_ms: now_ms.saturating_add(u64::from(self.timeout_ms)),
        });
        Some(AuthRecover {
            recover_id,
            session_gen,
            kind,
        })
    }

    pub(crate) fn on_result(
        &mut self,
        result: RecoverResult,
        session_gen: SessionGen,
    ) -> RecoverHit {
        let Some(live) = self.live else {
            return RecoverHit::None;
        };
        if result.recover_id != live.recover_id
            || result.session_gen != live.session_gen
            || session_gen != live.session_gen
        {
            return RecoverHit::None;
        }
        self.live = None;
        if result.ok {
            self.epoch = self.epoch.saturating_add(1);
            RecoverHit::Ok
        } else {
            RecoverHit::Fail
        }
    }

    pub(crate) fn expire(&mut self, now_ms: u64) -> bool {
        let Some(live) = self.live else {
            return false;
        };
        if live.deadline_ms > now_ms {
            return false;
        }
        self.live = None;
        true
    }

    pub(crate) fn clear(&mut self) {
        self.live = None;
    }
}

pub(crate) fn recoverable(class: AuthClass) -> bool {
    matches!(
        class,
        AuthClass::RefreshCredentials | AuthClass::RestartSession
    )
}
