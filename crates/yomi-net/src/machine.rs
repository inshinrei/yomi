use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::CancelGen;

use crate::config::RetryConfig;
use crate::retry::{retry_delay_ms, retryable_outcome, success_status, valid_status};
use crate::ring::ApiErrorsRing;
use crate::types::{
    ApiError, ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HostResult, HttpCall,
    HttpRequestEffect, NetAbort, NetError, NetFinish, NetOut, RequestScope,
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
            api_base: None,
            consecutive: 0,
            ring: ApiErrorsRing::new(),
            waiting: Vec::new(),
            inflight: Vec::new(),
            retrying: Vec::new(),
            cancel: CancelGen::default(),
        }
    }

    pub fn config(&self) -> RetryConfig {
        self.config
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

    /// Earliest retry deadline, if any call is waiting to retry.
    pub fn next_due_ms(&self) -> Option<u64> {
        self.retrying.iter().map(|wait| wait.due_ms).min()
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
        self.api_base = base;
        if self.api_base.is_some() {
            self.release_ready(now_ms, out);
        }
    }

    pub fn submit(&mut self, mut call: HttpCall, out: &mut NetOut) -> Result<(), NetError> {
        if self.known(call.req_id) {
            return Err(NetError::Duplicate);
        }
        if call.timeout_ms == 0 {
            call.timeout_ms = self.config.timeout_ms;
        }
        if !self.online {
            finish(call.req_id, 0, FinishKind::Offline, Vec::new(), out);
            return Ok(());
        }
        if self.held() >= usize::from(self.config.hold_cap) {
            return Err(NetError::Full);
        }
        if self.must_wait(&call) {
            self.waiting.push(call);
            return Ok(());
        }
        self.emit(call, 0, out);
        Ok(())
    }

    pub fn cancel(&mut self, req_id: u64, out: &mut NetOut) {
        if let Some(index) = self.waiting.iter().position(|call| call.req_id == req_id) {
            let call = self.waiting.remove(index);
            finish(call.req_id, 0, FinishKind::Cancelled, Vec::new(), out);
            return;
        }
        if let Some(index) = self
            .retrying
            .iter()
            .position(|wait| wait.live.call.req_id == req_id)
        {
            let wait = self.retrying.remove(index);
            finish(
                wait.live.call.req_id,
                0,
                FinishKind::Cancelled,
                Vec::new(),
                out,
            );
            return;
        }
        if let Some(index) = self
            .inflight
            .iter()
            .position(|live| live.call.req_id == req_id)
        {
            let live = self.inflight.remove(index);
            abort(live.call.req_id, live.cancel_gen, out);
            finish(live.call.req_id, 0, FinishKind::Cancelled, Vec::new(), out);
        }
    }

    pub fn on_outcome(
        &mut self,
        outcome: HostOutcome,
        now_ms: u64,
        jitter_u64: u64,
        out: &mut NetOut,
    ) {
        let Some(index) = self
            .inflight
            .iter()
            .position(|live| live.call.req_id == outcome.req_id)
        else {
            return;
        };
        if !outcome
            .cancel_gen
            .is_current(self.inflight[index].cancel_gen)
        {
            return;
        }
        let live = self.inflight.remove(index);
        if retryable_outcome(&outcome) {
            self.note_retryable(live.call.req_id, &outcome, now_ms);
            if live.attempt < self.config.extra_tries {
                let delay = retry_delay_ms(self.config, live.attempt, jitter_u64);
                self.retrying.push(RetryWait {
                    live,
                    due_ms: now_ms.saturating_add(u64::from(delay)),
                });
                return;
            }
            let (status, kind, body) = finish_parts(outcome);
            finish(live.call.req_id, status, kind, body, out);
            return;
        }
        self.consecutive = 0;
        match outcome.result {
            HostResult::Http { status, body } if success_status(status) => {
                finish(live.call.req_id, status, FinishKind::Ok, body, out);
            }
            HostResult::Http { status, body } => {
                self.record_error(live.call.req_id, status, ApiErrorKind::Http, now_ms);
                finish(live.call.req_id, status, FinishKind::Http, body, out);
            }
            HostResult::Transport | HostResult::Timeout => {}
        }
    }

    pub fn tick(&mut self, now_ms: u64, out: &mut NetOut) {
        if self.paused || !self.online {
            return;
        }
        self.release_ready(now_ms, out);
    }

    fn held(&self) -> usize {
        self.waiting.len() + self.inflight.len() + self.retrying.len()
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
        if call.scope == RequestScope::Anonymous {
            return false;
        }
        self.api_base.is_none() || !self.session_live || self.recovery_in_flight
    }

    fn emit(&mut self, call: HttpCall, attempt: u8, out: &mut NetOut) {
        let cancel_gen = self.cancel.next();
        out.send
            .push(effect_from(&call, cancel_gen, self.api_base.as_deref()));
        self.inflight.push(Live {
            call,
            cancel_gen,
            attempt,
        });
    }

    fn release_ready(&mut self, now_ms: u64, out: &mut NetOut) {
        if !self.online || self.paused {
            return;
        }
        self.release_due(now_ms, out);
        self.flush_waiting(out);
    }

    fn flush_waiting(&mut self, out: &mut NetOut) {
        let mut index = 0;
        while index < self.waiting.len() {
            if self.must_wait(&self.waiting[index]) {
                index += 1;
                continue;
            }
            let call = self.waiting.remove(index);
            self.emit(call, 0, out);
        }
    }

    fn release_due(&mut self, now_ms: u64, out: &mut NetOut) {
        let mut index = 0;
        while index < self.retrying.len() {
            if self.retrying[index].due_ms > now_ms
                || self.must_wait(&self.retrying[index].live.call)
            {
                index += 1;
                continue;
            }
            let wait = self.retrying.remove(index);
            let attempt = wait.live.attempt.saturating_add(1);
            self.emit(wait.live.call, attempt, out);
        }
    }

    fn fail_held(&mut self, out: &mut NetOut) {
        let waiting = core::mem::take(&mut self.waiting);
        for call in waiting {
            finish(call.req_id, 0, FinishKind::Offline, Vec::new(), out);
        }
        let retrying = core::mem::take(&mut self.retrying);
        for wait in retrying {
            finish(
                wait.live.call.req_id,
                0,
                FinishKind::Offline,
                Vec::new(),
                out,
            );
        }
        let inflight = core::mem::take(&mut self.inflight);
        for live in inflight {
            abort(live.call.req_id, live.cancel_gen, out);
            finish(live.call.req_id, 0, FinishKind::Offline, Vec::new(), out);
        }
    }

    fn note_retryable(&mut self, req_id: u64, outcome: &HostOutcome, now_ms: u64) {
        let (status, kind) = match &outcome.result {
            HostResult::Http { status, .. } if valid_status(*status) => {
                (*status, ApiErrorKind::Http)
            }
            HostResult::Timeout => (0, ApiErrorKind::Timeout),
            HostResult::Http { .. } | HostResult::Transport => (0, ApiErrorKind::Transport),
        };
        self.record_error(req_id, status, kind, now_ms);
        self.consecutive = self.consecutive.saturating_add(1);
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

fn effect_from(
    call: &HttpCall,
    cancel_gen: CancelGen,
    api_base: Option<&str>,
) -> HttpRequestEffect {
    HttpRequestEffect {
        req_id: call.req_id,
        method: call.method,
        url: compose_url(call, api_base),
        headers: call.headers.clone(),
        body: call.body.clone(),
        timeout_ms: call.timeout_ms,
        cancel_gen,
    }
}

fn compose_url(call: &HttpCall, api_base: Option<&str>) -> CompactString {
    if call.scope == RequestScope::Anonymous {
        return call.url.clone();
    }
    let Some(base) = api_base else {
        return call.url.clone();
    };
    let mut url = CompactString::from(base.trim_end_matches('/'));
    if !call.url.starts_with('/') {
        url.push('/');
    }
    url.push_str(&call.url);
    url
}

fn finish_parts(outcome: HostOutcome) -> (u16, FinishKind, Vec<u8>) {
    match outcome.result {
        HostResult::Http { status, body } if valid_status(status) => {
            (status, FinishKind::Http, body)
        }
        HostResult::Timeout => (0, FinishKind::Timeout, Vec::new()),
        HostResult::Http { .. } | HostResult::Transport => (0, FinishKind::Transport, Vec::new()),
    }
}
