use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::{BatchingQueue, CancelGen};

use crate::poll_config::PollConfig;
use crate::poll_url::poll_url_ok;
use crate::types::{
    ApiHealth, HostOutcome, HostResult, HttpMethod, HttpRequestEffect, NetAbort, RequestBody,
    RequestScope,
};

/// One inbound poll event. Wire bytes only; the codec edge decodes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollEvent {
    pub wire: Vec<u8>,
}

/// Already-split poll response. Parsing stays with the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollSplit {
    pub next_url: CompactString,
    pub events: Vec<PollEvent>,
    pub fetch_timeout_ms: u32,
    pub next_delay_ms: u32,
}

/// Host-visible poll output. A 2xx body waits in [`LongPollMachine::take_body`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PollOut {
    pub send: Vec<HttpRequestEffect>,
    pub abort: Vec<NetAbort>,
}

impl PollOut {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.send.clear();
        self.abort.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollError {
    Url,
    Split,
}

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Holding {
        req_id: u64,
        cancel_gen: CancelGen,
        deadline_ms: u64,
    },
    AwaitingSplit,
    Waiting {
        due_ms: u64,
    },
    Parked,
}

/// One long-poll loop. Only one request is outstanding.
///
/// The persisted URL is a cursor without session secrets. The host attaches
/// credentials when it executes [`HttpRequestEffect`]. This machine emits its
/// own effect and does not submit through [`crate::NetMachine`], so a hold
/// timeout is not an ordinary API failure and is not clamped to 120s.
pub struct LongPollMachine {
    config: PollConfig,
    fetch_base_url: CompactString,
    fetch_timeout_ms: u32,
    consecutive_timeouts: u8,
    backoff_ms: u32,
    online: bool,
    visible: bool,
    healthy: bool,
    session_live: bool,
    phase: Phase,
    cancel: CancelGen,
    next_req: u64,
    body: Option<Vec<u8>>,
    batch: BatchingQueue<PollEvent>,
    queued: usize,
    batch_opened_at: Option<u64>,
    pending_url: Option<CompactString>,
    pending_left: usize,
    flushing: Vec<PollEvent>,
    flush_url: Option<CompactString>,
}

impl LongPollMachine {
    pub fn new(config: PollConfig) -> Self {
        let config = config.clamped();
        Self {
            batch: BatchingQueue::new(
                usize::from(config.batch_items),
                config.batch_bytes as usize,
                u64::from(config.batch_window_ms),
            ),
            config,
            fetch_base_url: CompactString::new(""),
            fetch_timeout_ms: 0,
            consecutive_timeouts: 0,
            backoff_ms: 0,
            online: false,
            visible: true,
            healthy: true,
            session_live: false,
            phase: Phase::Idle,
            cancel: CancelGen::default(),
            next_req: 1,
            body: None,
            queued: 0,
            batch_opened_at: None,
            pending_url: None,
            pending_left: 0,
            flushing: Vec::new(),
            flush_url: None,
        }
    }

    pub fn fetch_base_url(&self) -> &str {
        &self.fetch_base_url
    }

    pub fn parked(&self) -> bool {
        matches!(self.phase, Phase::Parked)
    }

    pub fn paused(&self) -> bool {
        self.blocked()
    }

    pub fn queued(&self) -> usize {
        self.queued
    }

    /// Restore the persisted cursor. Rejects empty, over-cap, or non-http URLs.
    pub fn restore_url(&mut self, url: &str) -> Result<(), PollError> {
        if !poll_url_ok(url, self.config.url_max_bytes) {
            return Err(PollError::Url);
        }
        self.fetch_base_url = CompactString::from(url);
        Ok(())
    }

    pub fn set_session_live(&mut self, live: bool, now_ms: u64, out: &mut PollOut) {
        self.session_live = live;
        self.drive(now_ms, out);
    }

    pub fn set_online(&mut self, online: bool, now_ms: u64, out: &mut PollOut) {
        self.online = online;
        if online && matches!(self.phase, Phase::Parked) {
            self.phase = Phase::Idle;
        }
        self.drive(now_ms, out);
    }

    pub fn set_visible(&mut self, visible: bool, now_ms: u64, out: &mut PollOut) {
        self.visible = visible;
        if visible && matches!(self.phase, Phase::Parked) {
            self.phase = Phase::Idle;
        }
        self.drive(now_ms, out);
    }

    pub fn set_health(&mut self, health: ApiHealth, now_ms: u64, out: &mut PollOut) {
        self.healthy = matches!(health, ApiHealth::Available);
        self.drive(now_ms, out);
    }

    /// Unpark after a double timeout. Pause reasons still have to be clear.
    pub fn resume(&mut self, now_ms: u64, out: &mut PollOut) {
        if matches!(self.phase, Phase::Parked) {
            self.phase = Phase::Idle;
            self.consecutive_timeouts = 0;
        }
        self.drive(now_ms, out);
    }

    /// Drop queued events and abort the outstanding request.
    pub fn reset_session(&mut self, out: &mut PollOut) {
        self.session_live = false;
        self.abort_holding(out);
        self.body = None;
        self.batch.shutdown_discard();
        self.queued = 0;
        self.batch_opened_at = None;
        self.pending_url = None;
        self.pending_left = 0;
        self.flushing.clear();
        self.flush_url = None;
        self.phase = Phase::Idle;
        self.consecutive_timeouts = 0;
        self.backoff_ms = 0;
    }

    pub fn start(&mut self, now_ms: u64, out: &mut PollOut) {
        self.drive(now_ms, out);
    }

    pub fn take_body(&mut self) -> Option<Vec<u8>> {
        self.body.take()
    }

    pub fn on_outcome(&mut self, outcome: HostOutcome, now_ms: u64, out: &mut PollOut) {
        let Phase::Holding {
            req_id, cancel_gen, ..
        } = self.phase
        else {
            return;
        };
        if outcome.req_id != req_id || !outcome.cancel_gen.is_current(cancel_gen) {
            return;
        }
        match outcome.result {
            HostResult::Http { status, body } if (200..300).contains(&status) => {
                self.consecutive_timeouts = 0;
                self.backoff_ms = 0;
                self.body = Some(body);
                self.phase = Phase::AwaitingSplit;
            }
            HostResult::Timeout => self.on_timeout(now_ms, out),
            HostResult::Http { .. } | HostResult::Transport => self.on_backoff(now_ms, out),
        }
    }

    /// Queue a split response. Leftover events stay with the caller until a flush.
    pub fn accept_split(&mut self, split: PollSplit, now_ms: u64) -> Result<PollIngest, PollError> {
        if !matches!(self.phase, Phase::AwaitingSplit) {
            return Err(PollError::Split);
        }
        if !poll_url_ok(&split.next_url, self.config.url_max_bytes) {
            return Err(PollError::Url);
        }
        self.fetch_timeout_ms = split.fetch_timeout_ms;
        self.pending_url = Some(split.next_url);
        self.pending_left = split.events.len();
        let delay = self.config.clamp_delay_ms(split.next_delay_ms);
        self.phase = Phase::Waiting {
            due_ms: now_ms.saturating_add(u64::from(delay)),
        };
        let mut ingest = self.queue_events(split.events, now_ms);
        if self.pending_left == 0 && self.queued == 0 {
            ingest.flush = true;
        }
        Ok(ingest)
    }

    pub fn queue_events(&mut self, events: Vec<PollEvent>, now_ms: u64) -> PollIngest {
        let mut leftover = Vec::new();
        let mut flush = self.batch.should_flush(now_ms);
        for event in events {
            if !leftover.is_empty() {
                leftover.push(event);
                continue;
            }
            let bytes = event.wire.len();
            match self.batch.push(event, bytes, now_ms) {
                Ok(ready) => {
                    if self.queued == 0 {
                        self.batch_opened_at = Some(now_ms);
                    }
                    self.queued = self.queued.saturating_add(1);
                    flush |= ready;
                }
                Err(full) => {
                    leftover.push(full.0);
                    flush = true;
                }
            }
        }
        PollIngest { leftover, flush }
    }

    /// Drain the ready batch. The URL is included only when this drain finishes the response.
    pub fn begin_flush(&mut self, now_ms: u64) -> PollFlush {
        self.batch.drain_batch(&mut self.flushing, now_ms);
        let taken = self.flushing.len();
        self.queued = self.queued.saturating_sub(taken);
        if self.queued == 0 {
            self.batch_opened_at = None;
        }
        self.pending_left = self.pending_left.saturating_sub(taken);
        self.flush_url = if self.pending_left == 0 {
            self.pending_url.take()
        } else {
            None
        };
        PollFlush {
            events: self.flushing.clone(),
            url: self.flush_url.clone(),
        }
    }

    pub fn finish_flush(&mut self, now_ms: u64, out: &mut PollOut) {
        if let Some(url) = self.flush_url.take() {
            self.fetch_base_url = url;
        }
        self.flushing.clear();
        self.drive(now_ms, out);
    }

    pub fn abort_flush(&mut self) {
        let restored = self.flushing.len();
        for event in self.flushing.drain(..) {
            let bytes = event.wire.len();
            if self.batch.push(event, bytes, 0).is_ok() {
                self.queued = self.queued.saturating_add(1);
            }
        }
        if let Some(url) = self.flush_url.take() {
            self.pending_url = Some(url);
        }
        self.pending_left = self.pending_left.saturating_add(restored);
        if self.queued > 0 && self.batch_opened_at.is_none() {
            self.batch_opened_at = Some(0);
        }
    }

    pub fn tick(&mut self, now_ms: u64, out: &mut PollOut) {
        if let Phase::Holding {
            req_id,
            cancel_gen,
            deadline_ms,
        } = self.phase
            && deadline_ms <= now_ms
        {
            out.abort.push(NetAbort { req_id, cancel_gen });
            self.on_timeout(now_ms, out);
            return;
        }
        self.drive(now_ms, out);
    }

    /// Hold deadline, retry delay, or batch window. Empty batch emits no idle timer.
    pub fn next_due_ms(&self) -> Option<u64> {
        let mut due = match self.phase {
            Phase::Holding { deadline_ms, .. } => Some(deadline_ms),
            Phase::Waiting { due_ms } if !self.blocked() => Some(due_ms),
            Phase::Idle | Phase::AwaitingSplit | Phase::Parked | Phase::Waiting { .. } => None,
        };
        if let Some(opened) = self.batch_opened_at {
            let flush_at = opened.saturating_add(u64::from(self.config.batch_window_ms));
            due = Some(due.map_or(flush_at, |have| have.min(flush_at)));
        }
        due
    }

    pub fn should_flush(&self, now_ms: u64) -> bool {
        self.batch.should_flush(now_ms)
            || (self.pending_url.is_some() && self.queued == 0 && self.pending_left == 0)
    }

    fn blocked(&self) -> bool {
        !self.online || !self.visible || !self.healthy || !self.session_live
    }

    fn drive(&mut self, now_ms: u64, out: &mut PollOut) {
        if self.blocked() {
            self.abort_holding(out);
            if matches!(self.phase, Phase::Holding { .. }) {
                self.phase = Phase::Idle;
            }
            return;
        }
        match self.phase {
            Phase::Idle => self.send(now_ms, out),
            Phase::Waiting { due_ms } if due_ms <= now_ms => self.send(now_ms, out),
            Phase::Holding { .. }
            | Phase::AwaitingSplit
            | Phase::Waiting { .. }
            | Phase::Parked => {}
        }
    }

    fn send(&mut self, now_ms: u64, out: &mut PollOut) {
        if self.fetch_base_url.is_empty() || !self.flushing.is_empty() {
            return;
        }
        let timeout_ms = self.config.hold_timeout_ms(self.fetch_timeout_ms);
        let cancel_gen = self.cancel.next();
        let req_id = self.next_req;
        self.next_req = self.next_req.saturating_add(1);
        out.send.push(HttpRequestEffect {
            req_id,
            method: HttpMethod::Get,
            url: self.fetch_base_url.clone(),
            headers: Default::default(),
            body: RequestBody::Bytes(Vec::new()),
            timeout_ms,
            cancel_gen,
            scope: RequestScope::Session,
        });
        self.phase = Phase::Holding {
            req_id,
            cancel_gen,
            deadline_ms: now_ms.saturating_add(u64::from(timeout_ms)),
        };
    }

    fn abort_holding(&mut self, out: &mut PollOut) {
        if let Phase::Holding {
            req_id, cancel_gen, ..
        } = self.phase
        {
            out.abort.push(NetAbort { req_id, cancel_gen });
            self.phase = Phase::Idle;
        }
    }

    fn on_timeout(&mut self, now_ms: u64, out: &mut PollOut) {
        self.consecutive_timeouts = self.consecutive_timeouts.saturating_add(1);
        if self.consecutive_timeouts >= 2 {
            self.phase = Phase::Parked;
            return;
        }
        self.phase = Phase::Idle;
        self.drive(now_ms, out);
    }

    fn on_backoff(&mut self, now_ms: u64, out: &mut PollOut) {
        self.consecutive_timeouts = 0;
        self.backoff_ms = if self.backoff_ms == 0 {
            self.config.backoff_base_ms
        } else {
            self.backoff_ms
                .saturating_mul(2)
                .min(self.config.backoff_max_ms)
        };
        self.phase = Phase::Waiting {
            due_ms: now_ms.saturating_add(u64::from(self.backoff_ms)),
        };
        self.drive(now_ms, out);
    }
}

impl Default for LongPollMachine {
    fn default() -> Self {
        Self::new(PollConfig::DEFAULT)
    }
}

/// Result of queueing a split. `leftover` is never dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollIngest {
    pub leftover: Vec<PollEvent>,
    pub flush: bool,
}

/// Events and optional cursor for one `write_tx`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollFlush {
    pub events: Vec<PollEvent>,
    pub url: Option<CompactString>,
}
