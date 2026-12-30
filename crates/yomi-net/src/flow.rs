use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::Leave;

use crate::hold::{FlightId, HoldState, abort, fanout, finish, flight_id};
use crate::machine::NetMachine;
use crate::retry::classify;
use crate::types::{
    ApiErrorKind, AuthClass, FinishKind, HostOutcome, HostResult, NetOut, RecoverKind,
};

impl NetMachine {
    pub(crate) fn apply_outcome(
        &mut self,
        index: usize,
        outcome: HostOutcome,
        now_ms: u64,
        jitter_u64: u64,
        out: &mut NetOut,
    ) {
        if let HostResult::Http { status: 429, .. } = outcome.result
            && let Some(wait) = outcome.retry_after_ms
            && let Some(endpoint) = self.held[index].call.endpoint
        {
            self.rates.apply_retry_after(endpoint, wait, now_ms);
        }
        self.apply_class(
            index,
            classify(outcome.result),
            outcome.retry_after_ms,
            now_ms,
            jitter_u64,
            out,
        );
    }

    pub(crate) fn complete(
        &mut self,
        index: usize,
        status: u16,
        kind: FinishKind,
        body: Vec<u8>,
        etag: Option<CompactString>,
        out: &mut NetOut,
    ) {
        let req_id = self.held[index].call.req_id;
        if let Some(id) = flight_id(&self.held[index].call) {
            let waiters = self.flights.finish(&id).unwrap_or_default();
            self.waiters = self
                .waiters
                .saturating_sub(u16::try_from(waiters.len()).unwrap_or(u16::MAX));
            self.held.remove(index);
            fanout(&waiters, status, kind, body, etag, out);
            return;
        }
        self.waiters = self.waiters.saturating_sub(1);
        self.held.remove(index);
        finish(req_id, status, kind, body, etag, out);
    }

    pub(crate) fn finish_held(
        &mut self,
        index: usize,
        status: u16,
        kind: FinishKind,
        body: Vec<u8>,
        out: &mut NetOut,
    ) {
        if let HoldState::Inflight { cancel_gen, .. } = self.held[index].state {
            abort(self.held[index].call.req_id, cancel_gen, out);
        }
        self.complete(index, status, kind, body, None, out);
    }

    pub(crate) fn on_auth(
        &mut self,
        index: usize,
        status: u16,
        body: Vec<u8>,
        auth: AuthClass,
        now_ms: u64,
        out: &mut NetOut,
    ) {
        let kind = match auth {
            AuthClass::RefreshCredentials => RecoverKind::Refresh,
            AuthClass::RestartSession => RecoverKind::Restart,
            AuthClass::RequiresUser | AuthClass::NotAuth => {
                self.finish_auth(index, status, body, now_ms, out);
                return;
            }
        };
        if self.held[index].recovered {
            self.finish_auth(index, status, body, now_ms, out);
            return;
        }
        if self.held[index].sent_burst < self.recover.burst() {
            if self.recover.last_ok() {
                self.held[index].recovered = true;
                self.held[index].state = HoldState::Waiting;
                self.begin(index, self.held[index].attempt, now_ms, out);
            } else {
                self.finish_auth(index, status, body, now_ms, out);
            }
            return;
        }
        if let Some(recover) = self
            .recover
            .request(kind, now_ms, self.recover_sends_allowed())
        {
            out.recover = Some(recover);
        }
        self.held[index].state = HoldState::Parked { status, body };
    }

    pub(crate) fn fail_recovery(&mut self, now_ms: u64, out: &mut NetOut) {
        let mut index = 0;
        while index < self.held.len() {
            if !crate::hold::is_session(&self.held[index].call) {
                index += 1;
                continue;
            }
            if matches!(self.held[index].state, HoldState::Inflight { .. }) {
                index += 1;
                continue;
            }
            let (status, body) =
                if let HoldState::Parked { status, body } = &mut self.held[index].state {
                    let status = *status;
                    let body = core::mem::take(body);
                    self.record_error(
                        self.held[index].call.req_id,
                        status,
                        ApiErrorKind::Http,
                        now_ms,
                    );
                    (status, body)
                } else {
                    (0, Vec::new())
                };
            self.complete(index, status, FinishKind::Auth, body, None, out);
        }
    }

    pub(crate) fn unpark(&mut self) {
        for held in &mut self.held {
            if matches!(held.state, HoldState::Parked { .. }) {
                held.recovered = true;
                held.state = HoldState::Waiting;
            }
        }
    }

    pub(crate) fn cancel_waiter(&mut self, id: FlightId, req_id: u64, out: &mut NetOut) {
        match self.flights.leave(&id, &req_id) {
            Leave::Kept => {
                self.waiters = self.waiters.saturating_sub(1);
                finish(req_id, 0, FinishKind::Cancelled, Vec::new(), None, out);
            }
            Leave::Last => {
                self.waiters = self.waiters.saturating_sub(1);
                finish(req_id, 0, FinishKind::Cancelled, Vec::new(), None, out);
                if let Some(index) = self.owner_index(id) {
                    self.finish_held(index, 0, FinishKind::Cancelled, Vec::new(), out);
                }
            }
            Leave::Missing => {}
        }
    }

    fn finish_auth(
        &mut self,
        index: usize,
        status: u16,
        body: Vec<u8>,
        now_ms: u64,
        out: &mut NetOut,
    ) {
        self.consecutive = 0;
        self.record_error(
            self.held[index].call.req_id,
            status,
            ApiErrorKind::Http,
            now_ms,
        );
        self.complete(index, status, FinishKind::Auth, body, None, out);
    }
}
