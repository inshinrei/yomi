use yomi_core::NetEffect;
use yomi_prim::CancelGen;

use crate::config::RetryConfig;
use crate::core_bridge::call_from_core;
use crate::retry::{retry_delay_ms, retryable_outcome, success_status};
use crate::ring::ApiErrorsRing;
use crate::types::{
    ApiError, ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HttpCall, HttpRequestEffect,
    HttpRoute, NetError, NetFinish, NetOut, RequestScope,
};

struct Live {
    call: HttpCall,
    cancel_gen: CancelGen,
    attempt: u8,
}

struct RetryWait {
    live: Live,
    due_ms: u64,
}

/// Pure HTTP NetPort machine. Time and jitter enter as caller arguments.
pub struct NetMachine {
    config: RetryConfig,
    online: bool,
    paused: bool,
    session_live: bool,
    recovery_in_flight: bool,
    api_url_set: bool,
    session_gen: u32,
    health: ApiHealth,
    consecutive: u8,
    ring: ApiErrorsRing,
    waiting: Vec<HttpCall>,
    inflight: Vec<Live>,
    retrying: Vec<RetryWait>,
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
            api_url_set: false,
            session_gen: 0,
            health: ApiHealth::Available,
            consecutive: 0,
            ring: ApiErrorsRing::new(),
            waiting: Vec::new(),
            inflight: Vec::new(),
            retrying: Vec::new(),
            cancel: CancelGen::default(),
        }
    }

    pub fn with_defaults() -> Self {
        Self::new(RetryConfig::DEFAULT)
    }

    pub fn config(&self) -> RetryConfig {
        self.config
    }

    pub fn health(&self) -> ApiHealth {
        self.health
    }

    pub fn consecutive_failures(&self) -> u8 {
        self.consecutive
    }

    pub fn errors(&self) -> &ApiErrorsRing {
        &self.ring
    }

    pub fn waiting_len(&self) -> usize {
        self.waiting.len()
    }

    pub fn inflight_len(&self) -> usize {
        self.inflight.len()
    }

    pub fn session_gen(&self) -> u32 {
        self.session_gen
    }

    pub fn set_online(&mut self, online: bool, now_ms: u64, out: &mut Vec<NetOut>) {
        self.online = online;
        if online {
            self.flush_waiting(out);
        } else {
            self.fail_waiting(now_ms, out);
            self.fail_retrying(now_ms, out);
            self.fail_inflight(now_ms, out);
        }
    }

    /// Pause new sends for the iOS suspend barrier. Waiting calls stay parked.
    pub fn set_paused(&mut self, paused: bool, now_ms: u64, out: &mut Vec<NetOut>) {
        self.paused = paused;
        if !paused {
            self.release_due(now_ms, out);
            self.flush_waiting(out);
        }
    }

    pub fn set_session_live(&mut self, live: bool, out: &mut Vec<NetOut>) {
        self.session_live = live;
        if live {
            self.flush_waiting(out);
        }
    }

    /// F-025 seam: session calls park while recovery is in flight.
    pub fn set_recovery_in_flight(&mut self, in_flight: bool, out: &mut Vec<NetOut>) {
        self.recovery_in_flight = in_flight;
        if !in_flight {
            self.flush_waiting(out);
        }
    }

    pub fn set_api_url_ready(&mut self, ready: bool, out: &mut Vec<NetOut>) {
        self.api_url_set = ready;
        if ready {
            self.flush_waiting(out);
        }
    }

    pub fn set_session_gen(&mut self, session_gen: u32, out: &mut Vec<NetOut>) {
        if session_gen == self.session_gen {
            return;
        }
        self.session_gen = session_gen;
        self.drop_stale_session(out);
    }

    /// Consume a core `Effect::Net` ticket. HTTP route fields stay on the L2 caller.
    pub fn submit_core(
        &mut self,
        effect: NetEffect,
        route: HttpRoute,
        now_ms: u64,
        out: &mut Vec<NetOut>,
    ) -> Result<(), NetError> {
        self.submit(call_from_core(effect, route), now_ms, out)
    }

    pub fn submit(
        &mut self,
        mut call: HttpCall,
        now_ms: u64,
        out: &mut Vec<NetOut>,
    ) -> Result<(), NetError> {
        if self.known(call.req_id) {
            return Err(NetError::Duplicate);
        }
        if call.route.timeout_ms == 0 {
            call.route.timeout_ms = self.config.timeout_ms;
        }
        if call.route.session_gen != self.session_gen {
            self.finish(call, 0, FinishKind::Cancelled, Vec::new(), out);
            return Ok(());
        }
        if !self.online {
            self.finish_offline(call, now_ms, out);
            return Ok(());
        }
        if self.must_wait(&call) {
            return self.park(call);
        }
        if self.inflight.len() >= usize::from(self.config.inflight_cap) {
            return Err(NetError::InflightFull);
        }
        self.emit(call, 0, out);
        Ok(())
    }

    pub fn cancel(&mut self, req_id: u64, out: &mut Vec<NetOut>) {
        if let Some(index) = self.waiting.iter().position(|call| call.req_id == req_id) {
            let call = self.waiting.remove(index);
            self.finish(call, 0, FinishKind::Cancelled, Vec::new(), out);
            return;
        }
        if let Some(index) = self
            .retrying
            .iter()
            .position(|wait| wait.live.call.req_id == req_id)
        {
            let wait = self.retrying.remove(index);
            self.finish(wait.live.call, 0, FinishKind::Cancelled, Vec::new(), out);
            return;
        }
        if let Some(index) = self
            .inflight
            .iter()
            .position(|live| live.call.req_id == req_id)
        {
            let live = self.inflight.remove(index);
            self.finish(live.call, 0, FinishKind::Cancelled, Vec::new(), out);
        }
    }

    pub fn on_outcome(
        &mut self,
        outcome: HostOutcome,
        now_ms: u64,
        jitter_ms: u32,
        out: &mut Vec<NetOut>,
    ) {
        let Some(index) = self
            .inflight
            .iter()
            .position(|live| live.call.req_id == outcome.req_id())
        else {
            return;
        };
        if !outcome
            .cancel_gen()
            .is_current(self.inflight[index].cancel_gen)
            || outcome.session_gen() != self.session_gen
        {
            return;
        }
        let live = self.inflight.remove(index);
        if retryable_outcome(&outcome) {
            self.note_retryable(&live.call, &outcome, now_ms);
            if live.attempt < self.config.extra_tries {
                let delay = retry_delay_ms(self.config, live.attempt, jitter_ms);
                self.retrying.push(RetryWait {
                    live,
                    due_ms: now_ms.saturating_add(u64::from(delay)),
                });
                return;
            }
            let (status, body) = outcome_status_body(outcome);
            self.finish(live.call, status, FinishKind::Exhausted, body, out);
            return;
        }
        self.note_reachable();
        match outcome {
            HostOutcome::Http { status, body, .. } if success_status(status) => {
                self.finish(live.call, status, FinishKind::Ok, body, out);
            }
            HostOutcome::Http { status, body, .. } => {
                self.record_error(live.call.req_id, status, ApiErrorKind::Http, now_ms);
                self.finish(live.call, status, FinishKind::Http, body, out);
            }
            HostOutcome::Transport { .. } | HostOutcome::Timeout { .. } => {}
        }
    }

    pub fn tick(&mut self, now_ms: u64, out: &mut Vec<NetOut>) {
        if self.paused || !self.online {
            return;
        }
        self.release_due(now_ms, out);
        self.flush_waiting(out);
    }

    fn known(&self, req_id: u64) -> bool {
        self.waiting.iter().any(|call| call.req_id == req_id)
            || self.inflight.iter().any(|live| live.call.req_id == req_id)
            || self
                .retrying
                .iter()
                .any(|wait| wait.live.call.req_id == req_id)
    }

    fn must_wait(&self, call: &HttpCall) -> bool {
        if self.paused {
            return true;
        }
        if call.route.scope == RequestScope::Anonymous {
            return false;
        }
        !self.api_url_set || !self.session_live || self.recovery_in_flight
    }

    fn park(&mut self, call: HttpCall) -> Result<(), NetError> {
        if self.waiting.len() >= usize::from(self.config.wait_cap) {
            return Err(NetError::WaitFull);
        }
        self.waiting.push(call);
        Ok(())
    }

    fn emit(&mut self, call: HttpCall, attempt: u8, out: &mut Vec<NetOut>) {
        let cancel_gen = self.cancel.next();
        out.push(NetOut::Send(Box::new(effect_from(&call, cancel_gen))));
        self.inflight.push(Live {
            call,
            cancel_gen,
            attempt,
        });
    }

    fn flush_waiting(&mut self, out: &mut Vec<NetOut>) {
        if !self.online || self.paused {
            return;
        }
        let mut index = 0;
        while index < self.waiting.len() {
            if self.must_wait(&self.waiting[index]) {
                index += 1;
                continue;
            }
            if self.inflight.len() >= usize::from(self.config.inflight_cap) {
                break;
            }
            let call = self.waiting.remove(index);
            self.emit(call, 0, out);
        }
    }

    fn release_due(&mut self, now_ms: u64, out: &mut Vec<NetOut>) {
        let mut index = 0;
        while index < self.retrying.len() {
            if self.retrying[index].due_ms > now_ms {
                index += 1;
                continue;
            }
            if self.inflight.len() >= usize::from(self.config.inflight_cap) {
                break;
            }
            let wait = self.retrying.remove(index);
            let attempt = wait.live.attempt.saturating_add(1);
            self.emit(wait.live.call, attempt, out);
        }
    }

    fn fail_waiting(&mut self, now_ms: u64, out: &mut Vec<NetOut>) {
        let waiting = core::mem::take(&mut self.waiting);
        for call in waiting {
            self.finish_offline(call, now_ms, out);
        }
    }

    fn fail_retrying(&mut self, now_ms: u64, out: &mut Vec<NetOut>) {
        let retrying = core::mem::take(&mut self.retrying);
        for wait in retrying {
            self.finish_offline(wait.live.call, now_ms, out);
        }
    }

    fn fail_inflight(&mut self, now_ms: u64, out: &mut Vec<NetOut>) {
        let inflight = core::mem::take(&mut self.inflight);
        for live in inflight {
            self.finish_offline(live.call, now_ms, out);
        }
    }

    fn drop_stale_session(&mut self, out: &mut Vec<NetOut>) {
        let waiting = core::mem::take(&mut self.waiting);
        for call in waiting {
            if call.route.session_gen == self.session_gen {
                self.waiting.push(call);
            } else {
                self.finish(call, 0, FinishKind::Cancelled, Vec::new(), out);
            }
        }
        let retrying = core::mem::take(&mut self.retrying);
        for wait in retrying {
            if wait.live.call.route.session_gen == self.session_gen {
                self.retrying.push(wait);
            } else {
                self.finish(wait.live.call, 0, FinishKind::Cancelled, Vec::new(), out);
            }
        }
        let inflight = core::mem::take(&mut self.inflight);
        for live in inflight {
            if live.call.route.session_gen == self.session_gen {
                self.inflight.push(live);
            } else {
                self.finish(live.call, 0, FinishKind::Cancelled, Vec::new(), out);
            }
        }
    }

    fn finish_offline(&mut self, call: HttpCall, now_ms: u64, out: &mut Vec<NetOut>) {
        self.record_error(call.req_id, 0, ApiErrorKind::Offline, now_ms);
        self.finish(call, 0, FinishKind::Offline, Vec::new(), out);
    }

    fn note_retryable(&mut self, call: &HttpCall, outcome: &HostOutcome, now_ms: u64) {
        let (status, kind) = match outcome {
            HostOutcome::Http { status, .. } => (*status, ApiErrorKind::Http),
            HostOutcome::Transport { .. } => (0, ApiErrorKind::Transport),
            HostOutcome::Timeout { .. } => (0, ApiErrorKind::Timeout),
        };
        self.record_error(call.req_id, status, kind, now_ms);
        self.consecutive = self.consecutive.saturating_add(1);
        if self.consecutive >= self.config.health_trip {
            self.health = ApiHealth::Unavailable;
        }
    }

    fn note_reachable(&mut self) {
        self.consecutive = 0;
        self.health = ApiHealth::Available;
    }

    fn record_error(&mut self, req_id: u64, status: u16, kind: ApiErrorKind, now_ms: u64) {
        self.ring.push(ApiError {
            req_id,
            at_ms: now_ms,
            status,
            kind,
        });
    }

    fn finish(
        &mut self,
        call: HttpCall,
        status: u16,
        kind: FinishKind,
        body: Vec<u8>,
        out: &mut Vec<NetOut>,
    ) {
        out.push(NetOut::Finish(NetFinish {
            req_id: call.req_id,
            status,
            kind,
            body,
        }));
    }
}

fn effect_from(call: &HttpCall, cancel_gen: CancelGen) -> HttpRequestEffect {
    HttpRequestEffect {
        req_id: call.req_id,
        method: call.route.method,
        url: call.route.url.clone(),
        headers: call.route.headers.clone(),
        body: call.body.clone(),
        timeout_ms: call.route.timeout_ms,
        cancel_gen,
        session_gen: call.route.session_gen,
    }
}

fn outcome_status_body(outcome: HostOutcome) -> (u16, Vec<u8>) {
    match outcome {
        HostOutcome::Http { status, body, .. } => (status, body),
        HostOutcome::Transport { .. } | HostOutcome::Timeout { .. } => (0, Vec::new()),
    }
}
