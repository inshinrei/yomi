use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::CancelGen;

use crate::config::RetryConfig;
use crate::retry::{Class, classify, finish_kind, retry_delay_ms};
use crate::ring::ApiErrorsRing;
use crate::types::{
    ApiError, ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HttpCall, HttpRequestEffect,
    NetAbort, NetError, NetFinish, NetOut, Target,
};

#[derive(Clone, Copy)]
enum HoldState {
    Waiting,
    Inflight { cancel_gen: CancelGen },
    Retry { due_ms: u64 },
}

struct Held {
    call: HttpCall,
    attempt: u8,
    state: HoldState,
}

/// Pure HTTP NetPort machine. Time and jitter enter as caller arguments.
///
/// The L2 caller encodes request bytes through the codec edge before [`Self::submit`]
/// and decodes a finish body through `EdgeSession::decode`. This crate carries wire
/// bytes only.
pub struct NetMachine {
    config: RetryConfig,
    online: bool,
    paused: bool,
    session_live: bool,
    recovery_in_flight: bool,
    api_base: Option<CompactString>,
    consecutive: u8,
    ring: ApiErrorsRing,
    held: Vec<Held>,
    cancel: CancelGen,
}

impl NetMachine {
    pub fn new(config: RetryConfig) -> Self {
        Self {
            config: config.clamped(),
            online: false,
            paused: false,
            session_live: false,
            recovery_in_flight: false,
            api_base: None,
            consecutive: 0,
            ring: ApiErrorsRing::new(),
            held: Vec::new(),
            cancel: CancelGen::default(),
        }
    }

    pub fn health(&self) -> ApiHealth {
        if self.consecutive >= self.config.health_trip {
            ApiHealth::Unavailable
        } else {
            ApiHealth::Available
        }
    }

    pub fn errors(&self) -> &ApiErrorsRing {
        &self.ring
    }

    /// Earliest retry deadline that [`Self::tick`] would actually release.
    pub fn next_due_ms(&self) -> Option<u64> {
        self.held
            .iter()
            .filter(|held| self.send_url(&held.call).is_some())
            .filter_map(|held| match held.state {
                HoldState::Retry { due_ms } => Some(due_ms),
                HoldState::Waiting | HoldState::Inflight { .. } => None,
            })
            .min()
    }

    pub fn set_online(&mut self, online: bool, now_ms: u64, out: &mut NetOut) {
        self.online = online;
        if online {
            self.release_ready(now_ms, out);
        } else {
            self.fail_held(out);
        }
    }

    /// Pause new sends for the iOS suspend barrier. Held calls stay parked.
    pub fn set_paused(&mut self, paused: bool, now_ms: u64, out: &mut NetOut) {
        self.paused = paused;
        if !paused {
            self.release_ready(now_ms, out);
        }
    }

    pub fn set_session_live(&mut self, live: bool, now_ms: u64, out: &mut NetOut) {
        self.session_live = live;
        if live {
            self.release_ready(now_ms, out);
        }
    }

    /// F-025 seam: session calls park while recovery is in flight.
    pub fn set_recovery_in_flight(&mut self, in_flight: bool, now_ms: u64, out: &mut NetOut) {
        self.recovery_in_flight = in_flight;
        if !in_flight {
            self.release_ready(now_ms, out);
        }
    }

    pub fn set_api_base(&mut self, base: Option<CompactString>, now_ms: u64, out: &mut NetOut) {
        self.api_base = base.filter(|value| !value.is_empty());
        if self.api_base.is_some() {
            self.release_ready(now_ms, out);
        }
    }

    pub fn submit(&mut self, mut call: HttpCall, out: &mut NetOut) -> Result<(), NetError> {
        if self.held.iter().any(|held| held.call.req_id == call.req_id) {
            return Err(NetError::Duplicate);
        }
        if call.timeout_ms == 0 {
            call.timeout_ms = self.config.timeout_ms;
        }
        if !self.online {
            finish(call.req_id, 0, FinishKind::Offline, Vec::new(), out);
            return Ok(());
        }
        if self.held.len() >= usize::from(self.config.hold_cap) {
            return Err(NetError::Full);
        }
        match self.send_url(&call) {
            Some(url) => {
                self.held.push(Held {
                    call,
                    attempt: 0,
                    state: HoldState::Waiting,
                });
                let index = self.held.len() - 1;
                self.begin(index, 0, url, out);
            }
            None => self.held.push(Held {
                call,
                attempt: 0,
                state: HoldState::Waiting,
            }),
        }
        Ok(())
    }

    pub fn cancel(&mut self, req_id: u64, out: &mut NetOut) {
        let Some(index) = self.held.iter().position(|held| held.call.req_id == req_id) else {
            return;
        };
        let held = self.held.remove(index);
        if let HoldState::Inflight { cancel_gen } = held.state {
            abort(held.call.req_id, cancel_gen, out);
        }
        finish(held.call.req_id, 0, FinishKind::Cancelled, Vec::new(), out);
    }

    pub fn on_outcome(
        &mut self,
        outcome: HostOutcome,
        now_ms: u64,
        jitter_u64: u64,
        out: &mut NetOut,
    ) {
        let Some(index) = self.held.iter().position(|held| {
            held.call.req_id == outcome.req_id
                && matches!(
                    held.state,
                    HoldState::Inflight { cancel_gen } if outcome.cancel_gen.is_current(cancel_gen)
                )
        }) else {
            return;
        };
        match classify(outcome.result) {
            Class::Retryable { status, kind, body } => {
                let req_id = self.held[index].call.req_id;
                self.record_error(req_id, status, kind, now_ms);
                self.consecutive = self.consecutive.saturating_add(1);
                if self.held[index].attempt < self.config.extra_tries {
                    let delay = retry_delay_ms(self.config, self.held[index].attempt, jitter_u64);
                    self.held[index].state = HoldState::Retry {
                        due_ms: now_ms.saturating_add(u64::from(delay)),
                    };
                    return;
                }
                self.held.remove(index);
                finish(req_id, status, finish_kind(kind), body, out);
            }
            Class::Success { status, body } => {
                let req_id = self.held[index].call.req_id;
                self.held.remove(index);
                self.consecutive = 0;
                finish(req_id, status, FinishKind::Ok, body, out);
            }
            Class::Permanent { status, body } => {
                let req_id = self.held[index].call.req_id;
                self.held.remove(index);
                self.consecutive = 0;
                self.record_error(req_id, status, ApiErrorKind::Http, now_ms);
                finish(req_id, status, FinishKind::Http, body, out);
            }
        }
    }

    pub fn tick(&mut self, now_ms: u64, out: &mut NetOut) {
        self.release_ready(now_ms, out);
    }

    fn send_url(&self, call: &HttpCall) -> Option<CompactString> {
        if !self.online || self.paused {
            return None;
        }
        match &call.target {
            Target::Anonymous(url) => Some(url.clone()),
            Target::Session(path) => {
                if !self.session_live || self.recovery_in_flight {
                    return None;
                }
                self.api_base.as_deref().map(|base| join(base, path))
            }
        }
    }

    fn begin(&mut self, index: usize, attempt: u8, url: CompactString, out: &mut NetOut) {
        let cancel_gen = self.cancel.next();
        let call = &self.held[index].call;
        out.send.push(HttpRequestEffect {
            req_id: call.req_id,
            method: call.method,
            url,
            headers: call.headers.clone(),
            body: call.body.clone(),
            timeout_ms: call.timeout_ms,
            cancel_gen,
        });
        self.held[index].attempt = attempt;
        self.held[index].state = HoldState::Inflight { cancel_gen };
    }

    fn release_ready(&mut self, now_ms: u64, out: &mut NetOut) {
        let mut index = 0;
        while index < self.held.len() {
            let attempt = match self.held[index].state {
                HoldState::Waiting => self.held[index].attempt,
                HoldState::Retry { due_ms } if due_ms <= now_ms => {
                    self.held[index].attempt.saturating_add(1)
                }
                HoldState::Retry { .. } | HoldState::Inflight { .. } => {
                    index += 1;
                    continue;
                }
            };
            let Some(url) = self.send_url(&self.held[index].call) else {
                index += 1;
                continue;
            };
            self.begin(index, attempt, url, out);
            index += 1;
        }
    }

    fn fail_held(&mut self, out: &mut NetOut) {
        for held in self.held.drain(..) {
            if let HoldState::Inflight { cancel_gen } = held.state {
                abort(held.call.req_id, cancel_gen, out);
            }
            finish(held.call.req_id, 0, FinishKind::Offline, Vec::new(), out);
        }
    }

    fn record_error(&mut self, req_id: u64, status: u16, kind: ApiErrorKind, now_ms: u64) {
        self.ring.push(ApiError {
            req_id,
            at_ms: now_ms,
            status,
            kind,
        });
    }
}

impl Default for NetMachine {
    fn default() -> Self {
        Self::new(RetryConfig::DEFAULT)
    }
}

fn finish(req_id: u64, status: u16, kind: FinishKind, body: Vec<u8>, out: &mut NetOut) {
    out.finish.push(NetFinish {
        req_id,
        status,
        kind,
        body,
    });
}

fn abort(req_id: u64, cancel_gen: CancelGen, out: &mut NetOut) {
    out.abort.push(NetAbort { req_id, cancel_gen });
}

fn join(base: &str, path: &str) -> CompactString {
    let mut url = CompactString::from(base.trim_end_matches('/'));
    if !path.starts_with('/') {
        url.push('/');
    }
    url.push_str(path);
    url
}
