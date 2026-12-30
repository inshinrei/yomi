use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::CancelGen;

use crate::config::RetryConfig;
use crate::retry::{Class, classify, finish_kind, retry_delay_ms};
use crate::ring::ApiErrorsRing;
use crate::types::{
    ApiError, ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HostResult, HttpCall,
    HttpRequestEffect, NetAbort, NetError, NetFinish, NetOut, RequestScope, RetryLimit, Target,
};

#[derive(Clone, Copy)]
enum HoldState {
    Waiting,
    Inflight {
        cancel_gen: CancelGen,
        deadline_ms: u64,
    },
    Retry {
        due_ms: u64,
    },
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

    /// Earliest retry or inflight deadline that [`Self::tick`] would act on.
    pub fn next_due_ms(&self) -> Option<u64> {
        self.held
            .iter()
            .filter_map(|held| match held.state {
                HoldState::Retry { due_ms } if self.ready_target(&held.call).is_some() => {
                    Some(due_ms)
                }
                HoldState::Inflight { deadline_ms, .. } => Some(deadline_ms),
                HoldState::Retry { .. } | HoldState::Waiting => None,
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

    /// Pause session sends. Held session calls stay parked for this session.
    pub fn set_session_live(&mut self, live: bool, now_ms: u64, out: &mut NetOut) {
        self.session_live = live;
        if live {
            self.release_ready(now_ms, out);
        }
    }

    /// Drop every held session call and mark the session not live.
    pub fn reset_session(&mut self, out: &mut NetOut) {
        self.session_live = false;
        let mut index = 0;
        while index < self.held.len() {
            if !matches!(self.held[index].call.target, Target::Session(_)) {
                index += 1;
                continue;
            }
            drop_held(self.held.remove(index), FinishKind::Cancelled, out);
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

    pub fn submit(
        &mut self,
        mut call: HttpCall,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), NetError> {
        if self.held.iter().any(|held| held.call.req_id == call.req_id) {
            return Err(NetError::Duplicate);
        }
        call.timeout_ms = if call.timeout_ms == 0 {
            self.config.timeout_ms
        } else {
            call.timeout_ms.clamp(1, 120_000)
        };
        if !self.online {
            finish(call.req_id, 0, FinishKind::Offline, Vec::new(), None, out);
            return Ok(());
        }
        if self.held.len() >= usize::from(self.config.hold_cap) {
            return Err(NetError::Full);
        }
        self.held.push(Held {
            call,
            attempt: 0,
            state: HoldState::Waiting,
        });
        self.begin(self.held.len() - 1, 0, now_ms, out);
        Ok(())
    }

    pub fn cancel(&mut self, req_id: u64, out: &mut NetOut) {
        let Some(index) = self.held.iter().position(|held| held.call.req_id == req_id) else {
            return;
        };
        drop_held(self.held.remove(index), FinishKind::Cancelled, out);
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
                    HoldState::Inflight { cancel_gen, .. }
                        if outcome.cancel_gen.is_current(cancel_gen)
                )
        }) else {
            return;
        };
        let conditional = has_if_none_match(&self.held[index].call);
        let (class, etag) = classify(outcome.result, conditional);
        self.apply_class(index, class, etag, now_ms, jitter_u64, out);
    }

    pub fn tick(&mut self, now_ms: u64, jitter_u64: u64, out: &mut NetOut) {
        self.expire_inflight(now_ms, jitter_u64, out);
        self.release_ready(now_ms, out);
    }

    fn ready_target<'a>(&'a self, call: &'a HttpCall) -> Option<ReadyTarget<'a>> {
        if !self.online || self.paused {
            return None;
        }
        match &call.target {
            Target::Anonymous(url) => Some(ReadyTarget::Anonymous(url)),
            Target::Session(path) => {
                if !self.session_live || self.recovery_in_flight {
                    return None;
                }
                self.api_base
                    .as_deref()
                    .map(|base| ReadyTarget::Session { base, path })
            }
        }
    }

    fn begin(&mut self, index: usize, attempt: u8, now_ms: u64, out: &mut NetOut) {
        let Some(target) = self.ready_target(&self.held[index].call) else {
            return;
        };
        let scope = target.scope();
        let url = target.url();
        let cancel_gen = self.cancel.next();
        let call = &self.held[index].call;
        let timeout_ms = call.timeout_ms;
        out.send.push(HttpRequestEffect {
            req_id: call.req_id,
            method: call.method,
            url,
            headers: call.headers.clone(),
            body: call.body.clone(),
            timeout_ms,
            cancel_gen,
            scope,
        });
        self.held[index].attempt = attempt;
        self.held[index].state = HoldState::Inflight {
            cancel_gen,
            deadline_ms: now_ms.saturating_add(u64::from(timeout_ms)),
        };
    }

    fn release_ready(&mut self, now_ms: u64, out: &mut NetOut) {
        for index in 0..self.held.len() {
            let attempt = match self.held[index].state {
                HoldState::Waiting => self.held[index].attempt,
                HoldState::Retry { due_ms } if due_ms <= now_ms => {
                    self.held[index].attempt.saturating_add(1)
                }
                HoldState::Retry { .. } | HoldState::Inflight { .. } => continue,
            };
            self.begin(index, attempt, now_ms, out);
        }
    }

    fn expire_inflight(&mut self, now_ms: u64, jitter_u64: u64, out: &mut NetOut) {
        let mut index = 0;
        while index < self.held.len() {
            let HoldState::Inflight {
                cancel_gen,
                deadline_ms,
            } = self.held[index].state
            else {
                index += 1;
                continue;
            };
            if deadline_ms > now_ms {
                index += 1;
                continue;
            }
            abort(self.held[index].call.req_id, cancel_gen, out);
            let before = self.held.len();
            let (class, etag) = classify(HostResult::Timeout, false);
            self.apply_class(index, class, etag, now_ms, jitter_u64, out);
            if self.held.len() == before {
                index += 1;
            }
        }
    }

    fn apply_class(
        &mut self,
        index: usize,
        class: Class,
        etag: Option<CompactString>,
        now_ms: u64,
        jitter_u64: u64,
        out: &mut NetOut,
    ) {
        let req_id = self.held[index].call.req_id;
        let etag = etag.filter(|value| crate::etag::etag_ok(value, crate::etag::ETAG_MAX_BYTES));
        match class {
            Class::Retryable { status, kind, body } => {
                self.record_error(req_id, status, kind, now_ms);
                self.consecutive = self.consecutive.saturating_add(1);
                if self.held[index].attempt < self.retry_limit(&self.held[index].call) {
                    let delay = retry_delay_ms(self.config, self.held[index].attempt, jitter_u64);
                    self.held[index].state = HoldState::Retry {
                        due_ms: now_ms.saturating_add(u64::from(delay)),
                    };
                    return;
                }
                self.held.remove(index);
                finish(req_id, status, finish_kind(kind), body, etag, out);
            }
            Class::Success { status, body } => {
                self.held.remove(index);
                self.consecutive = 0;
                finish(req_id, status, FinishKind::Ok, body, etag, out);
            }
            Class::Permanent { status, body } => {
                self.held.remove(index);
                self.consecutive = 0;
                self.record_error(req_id, status, ApiErrorKind::Http, now_ms);
                finish(req_id, status, FinishKind::Http, body, etag, out);
            }
        }
    }

    fn retry_limit(&self, call: &HttpCall) -> u8 {
        let requested = match call.retry {
            RetryLimit::MethodDefault if call.method.retries_by_default() => {
                self.config.extra_tries
            }
            RetryLimit::MethodDefault => 0,
            RetryLimit::ExtraTries(extra) => extra,
        };
        requested.min(self.config.extra_tries)
    }

    fn fail_held(&mut self, out: &mut NetOut) {
        for held in self.held.drain(..) {
            drop_held(held, FinishKind::Offline, out);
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

fn finish(
    req_id: u64,
    status: u16,
    kind: FinishKind,
    body: Vec<u8>,
    etag: Option<CompactString>,
    out: &mut NetOut,
) {
    out.finish.push(NetFinish {
        req_id,
        status,
        kind,
        body,
        etag,
    });
}

fn abort(req_id: u64, cancel_gen: CancelGen, out: &mut NetOut) {
    out.abort.push(NetAbort { req_id, cancel_gen });
}

fn drop_held(held: Held, kind: FinishKind, out: &mut NetOut) {
    if let HoldState::Inflight { cancel_gen, .. } = held.state {
        abort(held.call.req_id, cancel_gen, out);
    }
    finish(held.call.req_id, 0, kind, Vec::new(), None, out);
}

fn has_if_none_match(call: &HttpCall) -> bool {
    call.headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("if-none-match") && !value.is_empty())
}

enum ReadyTarget<'a> {
    Anonymous(&'a str),
    Session { base: &'a str, path: &'a str },
}

impl ReadyTarget<'_> {
    fn url(self) -> CompactString {
        match self {
            Self::Anonymous(url) => CompactString::from(url),
            Self::Session { base, path } => join(base, path),
        }
    }

    fn scope(&self) -> RequestScope {
        match self {
            Self::Anonymous(_) => RequestScope::Anonymous,
            Self::Session { .. } => RequestScope::Session,
        }
    }
}

fn join(base: &str, path: &str) -> CompactString {
    let mut url = CompactString::from(base.trim_end_matches('/'));
    if !path.starts_with('/') {
        url.push('/');
    }
    url.push_str(path);
    url
}
