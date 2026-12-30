use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::{CancelGen, FlightRole};

use crate::config::{LimitConfig, RetryConfig};
use crate::dedupe::{Flights, flight_key};
use crate::hold::{Held, HoldState, abort, drop_held, finish, is_session, push_send, ready_target};
use crate::rate::Rates;
use crate::recover::{RecoverHit, Recovery};
use crate::retry::{Class, classify, finish_kind, retry_delay_ms};
use crate::ring::ApiErrorsRing;
use crate::types::{
    ApiError, ApiErrorKind, ApiHealth, AuthClass, EndpointId, FinishKind, HostOutcome, HostResult,
    HttpCall, NetError, NetOut, RecoverResult, RetryLimit, SessionGen,
};

/// Pure HTTP NetPort machine. Time and jitter enter as caller arguments.
///
/// The L2 caller encodes request bytes through the codec edge before [`Self::submit`]
/// and decodes a finish body through `EdgeSession::decode`. This crate carries wire
/// bytes only.
pub struct NetMachine {
    pub(crate) config: RetryConfig,
    pub(crate) online: bool,
    pub(crate) paused: bool,
    pub(crate) session_live: bool,
    pub(crate) session_gen: SessionGen,
    pub(crate) api_base: Option<CompactString>,
    pub(crate) consecutive: u8,
    pub(crate) ring: ApiErrorsRing,
    pub(crate) held: Vec<Held>,
    pub(crate) cancel: CancelGen,
    pub(crate) flights: Flights,
    pub(crate) rates: Rates,
    pub(crate) recover: Recovery,
}

impl NetMachine {
    pub fn new(config: RetryConfig) -> Self {
        Self::with_limits(config, LimitConfig::DEFAULT)
    }

    pub fn with_limits(config: RetryConfig, limits: LimitConfig) -> Self {
        let limits = limits.clamped();
        Self {
            config: config.clamped(),
            online: false,
            paused: false,
            session_live: false,
            session_gen: SessionGen(0),
            api_base: None,
            consecutive: 0,
            ring: ApiErrorsRing::new(),
            held: Vec::new(),
            cancel: CancelGen::default(),
            flights: Flights::new(),
            rates: Rates::new(limits.max_endpoints, limits.retry_after_max_ms),
            recover: Recovery::new(limits.recover_timeout_ms),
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

    pub fn session_gen(&self) -> SessionGen {
        self.session_gen
    }

    /// Earliest retry, throttle, inflight, or recovery deadline that [`Self::tick`] would act on.
    pub fn next_due_ms(&self) -> Option<u64> {
        let held = self.held.iter().filter_map(|held| match held.state {
            HoldState::Retry { due_ms } | HoldState::Throttle { due_ms }
                if due_ms != u64::MAX && self.gate(&held.call).is_some() =>
            {
                Some(due_ms)
            }
            HoldState::Inflight { deadline_ms, .. } | HoldState::Wire { deadline_ms, .. } => {
                Some(deadline_ms)
            }
            HoldState::Retry { .. }
            | HoldState::Throttle { .. }
            | HoldState::Waiting
            | HoldState::Follow { .. }
            | HoldState::Parked => None,
        });
        held.chain(self.recover.deadline_ms()).min()
    }

    pub fn set_online(&mut self, online: bool, now_ms: u64, out: &mut NetOut) {
        self.online = online;
        if online {
            self.release_ready(now_ms, out);
        } else {
            self.fail_all(FinishKind::Offline, out);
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

    /// Drop session calls, recovery, and dedupe entries. Anonymous work stays.
    pub fn reset_session(&mut self, out: &mut NetOut) {
        self.session_live = false;
        self.session_gen = SessionGen(self.session_gen.0.saturating_add(1));
        self.recover.clear();
        self.drop_flights(FinishKind::Cancelled, out);
        let mut index = 0;
        while index < self.held.len() {
            if !is_session(&self.held[index].call) {
                self.held[index].call.dedupe = None;
                index += 1;
                continue;
            }
            drop_held(self.held.remove(index), FinishKind::Cancelled, out);
        }
    }

    pub fn set_api_base(&mut self, base: Option<CompactString>, now_ms: u64, out: &mut NetOut) {
        self.api_base = base.filter(|value| !value.is_empty());
        if self.api_base.is_some() {
            self.release_ready(now_ms, out);
        }
    }

    /// Declare one endpoint bucket. Capacity 0 can never admit a request.
    pub fn declare_endpoint(
        &mut self,
        id: EndpointId,
        capacity: u32,
        refill_per_sec: u32,
        now_ms: u64,
    ) -> Result<(), NetError> {
        self.rates.declare(id, capacity, refill_per_sec, now_ms)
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
        if let Some(endpoint) = call.endpoint
            && !self.rates.known(endpoint)
        {
            return Err(NetError::UnknownEndpoint);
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
        if let Some(key) = flight_key(&call) {
            match self.flights.join(key, call.req_id) {
                Ok(FlightRole::Follower) => {
                    self.held.push(Held {
                        call,
                        attempt: 0,
                        state: HoldState::Follow { key },
                        recovered: false,
                        sent_epoch: self.recover.epoch(),
                    });
                    return Ok(());
                }
                Ok(FlightRole::Leader) => {}
                Err(_) => return Err(NetError::Full),
            }
        }
        self.held.push(Held {
            call,
            attempt: 0,
            state: HoldState::Waiting,
            recovered: false,
            sent_epoch: self.recover.epoch(),
        });
        self.begin(self.held.len() - 1, 0, now_ms, out);
        Ok(())
    }

    pub fn cancel(&mut self, req_id: u64, out: &mut NetOut) {
        let Some(index) = self.held.iter().position(|held| held.call.req_id == req_id) else {
            return;
        };
        if matches!(self.held[index].state, HoldState::Wire { .. }) {
            return;
        }
        if let Some(key) = flight_key(&self.held[index].call) {
            self.cancel_flight(index, key, out);
            return;
        }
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
                && match held.state {
                    HoldState::Inflight { cancel_gen, .. } | HoldState::Wire { cancel_gen, .. } => {
                        outcome.cancel_gen.is_current(cancel_gen)
                            && (!is_session(&held.call) || outcome.session_gen == self.session_gen)
                    }
                    _ => false,
                }
        }) else {
            return;
        };
        if is_session(&self.held[index].call) && outcome.auth != AuthClass::NotAuth {
            self.on_auth(index, outcome, now_ms, out);
            return;
        }
        self.apply_outcome(index, outcome, now_ms, jitter_u64, out);
    }

    pub fn on_recover(&mut self, result: RecoverResult, now_ms: u64, out: &mut NetOut) {
        match self.recover.on_result(result, self.session_gen) {
            RecoverHit::None => {}
            RecoverHit::Ok => {
                self.unpark(true);
                self.release_ready(now_ms, out);
            }
            RecoverHit::Fail => self.fail_parked(FinishKind::Http, out),
        }
    }

    pub fn tick(&mut self, now_ms: u64, jitter_u64: u64, out: &mut NetOut) {
        if self.recover.expire(now_ms) {
            self.fail_parked(FinishKind::Timeout, out);
        }
        self.expire_inflight(now_ms, jitter_u64, out);
        self.release_ready(now_ms, out);
    }

    fn gate<'a>(&'a self, call: &'a HttpCall) -> Option<crate::hold::ReadyTarget<'a>> {
        ready_target(
            self.online,
            self.paused,
            self.session_live,
            self.recover.in_flight(),
            self.api_base.as_deref(),
            call,
        )
    }

    pub(crate) fn begin(&mut self, index: usize, attempt: u8, now_ms: u64, out: &mut NetOut) {
        if matches!(
            self.held[index].state,
            HoldState::Follow { .. } | HoldState::Parked
        ) {
            return;
        }
        let Some(target) = self.gate(&self.held[index].call) else {
            return;
        };
        let scope = target.scope();
        let url = target.url();
        if let Some(endpoint) = self.held[index].call.endpoint {
            match self.rates.try_take(endpoint, now_ms) {
                Ok(()) => {}
                Err(wait) => {
                    self.held[index].attempt = attempt;
                    self.held[index].state = HoldState::Throttle {
                        due_ms: if wait == u64::MAX {
                            u64::MAX
                        } else {
                            now_ms.saturating_add(wait)
                        },
                    };
                    return;
                }
            }
        }
        let cancel_gen = self.cancel.next();
        let session_gen = self.session_gen;
        let timeout_ms = self.held[index].call.timeout_ms;
        push_send(
            &self.held[index].call,
            url,
            cancel_gen,
            scope,
            session_gen,
            out,
        );
        self.held[index].attempt = attempt;
        self.held[index].sent_epoch = self.recover.epoch();
        self.held[index].state = HoldState::Inflight {
            cancel_gen,
            deadline_ms: now_ms.saturating_add(u64::from(timeout_ms)),
        };
    }

    fn release_ready(&mut self, now_ms: u64, out: &mut NetOut) {
        for index in 0..self.held.len() {
            let attempt = match self.held[index].state {
                HoldState::Waiting => self.held[index].attempt,
                HoldState::Retry { due_ms } | HoldState::Throttle { due_ms }
                    if due_ms <= now_ms =>
                {
                    if matches!(self.held[index].state, HoldState::Retry { .. }) {
                        self.held[index].attempt.saturating_add(1)
                    } else {
                        self.held[index].attempt
                    }
                }
                HoldState::Retry { .. }
                | HoldState::Throttle { .. }
                | HoldState::Inflight { .. }
                | HoldState::Follow { .. }
                | HoldState::Parked
                | HoldState::Wire { .. } => continue,
            };
            self.begin(index, attempt, now_ms, out);
        }
    }

    fn expire_inflight(&mut self, now_ms: u64, jitter_u64: u64, out: &mut NetOut) {
        let mut index = 0;
        while index < self.held.len() {
            let (cancel_gen, deadline_ms) = match self.held[index].state {
                HoldState::Inflight {
                    cancel_gen,
                    deadline_ms,
                }
                | HoldState::Wire {
                    cancel_gen,
                    deadline_ms,
                    ..
                } => (cancel_gen, deadline_ms),
                _ => {
                    index += 1;
                    continue;
                }
            };
            if deadline_ms > now_ms {
                index += 1;
                continue;
            }
            abort(self.held[index].call.req_id, cancel_gen, out);
            let before = self.held.len();
            self.apply_class(
                index,
                classify(HostResult::Timeout),
                None,
                now_ms,
                jitter_u64,
                out,
            );
            if self.held.len() == before {
                index += 1;
            }
        }
    }

    pub(crate) fn apply_class(
        &mut self,
        index: usize,
        class: Class,
        retry_after_ms: Option<u32>,
        now_ms: u64,
        jitter_u64: u64,
        out: &mut NetOut,
    ) {
        let req_id = self.held[index].call.req_id;
        match class {
            Class::Retryable { status, kind, body } => {
                self.record_error(req_id, status, kind, now_ms);
                self.consecutive = self.consecutive.saturating_add(1);
                if self.held[index].attempt < self.retry_limit(&self.held[index].call) {
                    let mut delay = u64::from(retry_delay_ms(
                        self.config,
                        self.held[index].attempt,
                        jitter_u64,
                    ));
                    if status == 429
                        && let Some(wait) = retry_after_ms
                    {
                        delay = delay.max(self.rates.clamp_retry_after(wait));
                    }
                    self.held[index].state = HoldState::Retry {
                        due_ms: now_ms.saturating_add(delay),
                    };
                    return;
                }
                self.complete(index, status, finish_kind(kind), body, None, out);
            }
            Class::Success { status, body, etag } => {
                self.consecutive = 0;
                let etag =
                    etag.filter(|value| crate::etag_poll::etag_ok(value, crate::ETAG_MAX_BYTES));
                self.complete(index, status, FinishKind::Ok, body, etag, out);
            }
            Class::Permanent { status, body } => {
                self.consecutive = 0;
                self.record_error(req_id, status, ApiErrorKind::Http, now_ms);
                self.complete(index, status, FinishKind::Http, body, None, out);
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

    fn fail_all(&mut self, kind: FinishKind, out: &mut NetOut) {
        self.recover.clear();
        self.flights.clear();
        for held in self.held.drain(..) {
            drop_held(held, kind, out);
        }
    }

    pub(crate) fn record_error(
        &mut self,
        req_id: u64,
        status: u16,
        kind: ApiErrorKind,
        now_ms: u64,
    ) {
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
