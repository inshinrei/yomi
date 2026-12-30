use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::Leave;

use crate::dedupe::flight_key;
use crate::hold::{HoldState, drop_held, fanout, finish};
use crate::machine::NetMachine;
use crate::recover::recoverable;
use crate::retry::classify;
use crate::types::{
    ApiErrorKind, AuthClass, FinishKind, FlightKey, HostOutcome, HostResult, NetOut,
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
        let key = flight_key(&self.held[index].call).or(match self.held[index].state {
            HoldState::Wire { key, .. } => Some(key),
            _ => None,
        });
        if let Some(key) = key {
            let waiters = self.flights.finish(key).unwrap_or_default();
            self.held.remove(index);
            let mut rest = 0;
            while rest < self.held.len() {
                if matches!(self.held[rest].state, HoldState::Follow { key: held } if held == key) {
                    self.held.remove(rest);
                } else {
                    rest += 1;
                }
            }
            fanout(&waiters, status, kind, &body, etag.as_ref(), out);
            return;
        }
        self.held.remove(index);
        finish(req_id, status, kind, body, etag, out);
    }

    pub(crate) fn on_auth(
        &mut self,
        index: usize,
        outcome: HostOutcome,
        now_ms: u64,
        out: &mut NetOut,
    ) {
        let (status, body) = match outcome.result {
            HostResult::Http { status, body, .. } => (status, body),
            HostResult::Transport | HostResult::Timeout => (0, Vec::new()),
        };
        if outcome.auth == AuthClass::RequiresUser || !recoverable(outcome.auth) {
            self.consecutive = 0;
            self.record_error(
                self.held[index].call.req_id,
                status,
                ApiErrorKind::Http,
                now_ms,
            );
            self.complete(index, status, FinishKind::Http, body, None, out);
            return;
        }
        if self.held[index].recovered {
            self.complete(index, status, FinishKind::Http, body, None, out);
            return;
        }
        if self.held[index].sent_epoch < self.recover.epoch() {
            self.held[index].recovered = true;
            self.held[index].state = HoldState::Waiting;
            self.begin(index, self.held[index].attempt, now_ms, out);
            return;
        }
        if let Some(recover) = self.recover.start(outcome.auth, self.session_gen, now_ms) {
            out.recover = Some(recover);
        }
        self.held[index].state = HoldState::Parked;
    }

    pub(crate) fn fail_parked(&mut self, kind: FinishKind, out: &mut NetOut) {
        let mut index = 0;
        while index < self.held.len() {
            if matches!(self.held[index].state, HoldState::Parked) {
                self.complete(index, 0, kind, Vec::new(), None, out);
            } else {
                index += 1;
            }
        }
    }

    pub(crate) fn unpark(&mut self, recovered: bool) {
        for held in &mut self.held {
            if matches!(held.state, HoldState::Parked) {
                held.recovered = recovered;
                held.state = HoldState::Waiting;
            }
        }
    }

    pub(crate) fn cancel_flight(&mut self, index: usize, key: FlightKey, out: &mut NetOut) {
        let req_id = self.held[index].call.req_id;
        match self.flights.leave(key, req_id) {
            Leave::Missing => {
                drop_held(self.held.remove(index), FinishKind::Cancelled, out);
            }
            Leave::Last => {
                drop_held(self.held.remove(index), FinishKind::Cancelled, out);
                self.abort_wire(key, out);
            }
            Leave::Kept => {
                let state = self.held[index].state;
                finish(req_id, 0, FinishKind::Cancelled, Vec::new(), None, out);
                match state {
                    HoldState::Inflight {
                        cancel_gen,
                        deadline_ms,
                    } => {
                        self.held[index].state = HoldState::Wire {
                            cancel_gen,
                            deadline_ms,
                            key,
                        };
                    }
                    HoldState::Follow { .. } => {
                        self.held.remove(index);
                    }
                    HoldState::Waiting
                    | HoldState::Retry { .. }
                    | HoldState::Throttle { .. }
                    | HoldState::Parked => {
                        self.held.remove(index);
                        self.promote(key);
                    }
                    HoldState::Wire { .. } => {}
                }
            }
        }
    }

    pub(crate) fn drop_flights(&mut self, kind: FinishKind, out: &mut NetOut) {
        let mut index = 0;
        while index < self.held.len() {
            if matches!(
                self.held[index].state,
                HoldState::Follow { .. } | HoldState::Wire { .. }
            ) {
                drop_held(self.held.remove(index), kind, out);
            } else {
                index += 1;
            }
        }
        self.flights.clear();
    }

    fn abort_wire(&mut self, key: FlightKey, out: &mut NetOut) {
        if let Some(index) = self.held.iter().position(
            |held| matches!(held.state, HoldState::Wire { key: held_key, .. } if held_key == key),
        ) {
            drop_held(self.held.remove(index), FinishKind::Cancelled, out);
        }
    }

    fn promote(&mut self, key: FlightKey) {
        if let Some(index) = self.held.iter().position(
            |held| matches!(held.state, HoldState::Follow { key: held_key } if held_key == key),
        ) {
            self.held[index].state = HoldState::Waiting;
        }
    }
}
