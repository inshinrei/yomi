use alloc::collections::VecDeque;
use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::{BatchingQueue, CancelGen};
use yomi_storage::{StorageError, StorageTx};

use crate::poll_config::{BATCH_BYTES, BATCH_ITEMS, BATCH_WINDOW_MS, PollConfig};
use crate::poll_url::{poll_url_ok, poll_url_rotate_ok};
use crate::types::{
    ApiHealth, HostOutcome, HostResult, HttpMethod, HttpRequestEffect, NetAbort, RequestBody,
    RequestScope,
};

/// Already-split poll response. Parsing stays with the caller.
/// `next_url` of `None` keeps the current cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollSplit {
    pub next_url: Option<CompactString>,
    pub events: Vec<Vec<u8>>,
    pub fetch_timeout_ms: u32,
    pub next_delay_ms: u32,
}

/// Host-visible poll output.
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
    Busy,
    Split,
}

/// Flush failure. A skipped cursor write is a failed flush.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlushError<E> {
    Commit(E),
    Cursor,
}

/// One borrowed commit batch. The cursor is written through [`Self::write_cursor`].
pub struct PollBatch<'a> {
    events: &'a [Vec<u8>],
    cursor: Option<&'a str>,
    wrote: bool,
}

impl PollBatch<'_> {
    pub fn events(&self) -> &[Vec<u8>] {
        self.events
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor
    }

    pub fn write_cursor(&mut self, tx: &mut dyn StorageTx) -> Result<(), StorageError> {
        if let Some(url) = self.cursor {
            tx.put_poll_url(url)?;
        }
        self.wrote = true;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Holding {
        cancel_gen: CancelGen,
        deadline_ms: u64,
    },
    Committing {
        due_ms: u64,
        commit_at_ms: u64,
    },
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
/// `req_id` is caller-chosen and stays fixed; [`CancelGen`] distinguishes attempts.
pub struct LongPollMachine {
    config: PollConfig,
    req_id: u64,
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
    batch: BatchingQueue<Vec<u8>>,
    pending: VecDeque<Vec<u8>>,
    pending_url: Option<CompactString>,
    cleared: Vec<Vec<u8>>,
}

impl LongPollMachine {
    pub fn new(req_id: u64, config: PollConfig) -> Self {
        Self {
            config: config.clamped(),
            req_id,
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
            batch: BatchingQueue::new(BATCH_ITEMS, BATCH_BYTES, BATCH_WINDOW_MS),
            pending: VecDeque::new(),
            pending_url: None,
            cleared: Vec::new(),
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

    /// Restore the persisted cursor while idle, then start if ready.
    pub fn restore_url(
        &mut self,
        url: &str,
        now_ms: u64,
        out: &mut PollOut,
    ) -> Result<(), PollError> {
        if !matches!(self.phase, Phase::Idle) {
            return Err(PollError::Busy);
        }
        if !poll_url_ok(url) {
            return Err(PollError::Url);
        }
        self.fetch_base_url = CompactString::from(url);
        self.drive(now_ms, out);
        Ok(())
    }

    pub fn set_session_live(&mut self, live: bool, now_ms: u64, out: &mut PollOut) {
        self.apply_gate(now_ms, out, |machine| machine.session_live = live);
    }

    pub fn set_online(&mut self, online: bool, now_ms: u64, out: &mut PollOut) {
        self.apply_gate(now_ms, out, |machine| machine.online = online);
    }

    pub fn set_visible(&mut self, visible: bool, now_ms: u64, out: &mut PollOut) {
        self.apply_gate(now_ms, out, |machine| machine.visible = visible);
    }

    pub fn set_health(&mut self, health: ApiHealth, now_ms: u64, out: &mut PollOut) {
        let healthy = matches!(health, ApiHealth::Available);
        self.apply_gate(now_ms, out, |machine| machine.healthy = healthy);
    }

    /// Unpark after a double timeout. Pause reasons still have to be clear.
    pub fn resume(&mut self, now_ms: u64, out: &mut PollOut) {
        if matches!(self.phase, Phase::Parked) {
            self.phase = Phase::Idle;
            self.consecutive_timeouts = 0;
        }
        self.drive(now_ms, out);
    }

    /// Drop queued events, abort the outstanding request, and clear the cursor.
    pub fn reset_session(&mut self, out: &mut PollOut) {
        self.session_live = false;
        self.abort_holding(out);
        self.batch.shutdown_discard();
        self.pending.clear();
        self.pending_url = None;
        self.cleared.clear();
        self.fetch_base_url = CompactString::new("");
        self.fetch_timeout_ms = 0;
        self.phase = Phase::Idle;
        self.consecutive_timeouts = 0;
        self.backoff_ms = 0;
    }

    pub fn on_outcome<F>(&mut self, outcome: HostOutcome, now_ms: u64, out: &mut PollOut, split: F)
    where
        F: FnOnce(&[u8]) -> Result<PollSplit, PollError>,
    {
        let Phase::Holding { cancel_gen, .. } = self.phase else {
            return;
        };
        if outcome.req_id != self.req_id || !outcome.cancel_gen.is_current(cancel_gen) {
            return;
        }
        match outcome.result {
            HostResult::Http { status, body } if (200..300).contains(&status) => {
                self.accept_body(&body, split, now_ms, out);
            }
            HostResult::Timeout => self.on_timeout(now_ms, out),
            HostResult::Http { .. } | HostResult::Transport => self.on_backoff(now_ms),
        }
    }

    /// Commit at most one batch. On error the queued events stay untouched.
    pub fn flush<E, F>(
        &mut self,
        now_ms: u64,
        out: &mut PollOut,
        commit: F,
    ) -> Result<(), FlushError<E>>
    where
        F: FnOnce(&mut PollBatch<'_>) -> Result<(), E>,
    {
        let Phase::Committing { due_ms, .. } = self.phase else {
            return Ok(());
        };
        if self.suspend_blocked() || !self.needs_flush(now_ms) {
            return Ok(());
        }
        let cursor = if self.pending.is_empty() {
            self.pending_url.as_deref()
        } else {
            None
        };
        let mut batch = PollBatch {
            events: self.batch.make_contiguous(),
            cursor,
            wrote: false,
        };
        commit(&mut batch).map_err(FlushError::Commit)?;
        if batch.cursor.is_some() && !batch.wrote {
            return Err(FlushError::Cursor);
        }
        let finished = self.pending.is_empty();
        self.cleared.clear();
        self.batch.drain_batch(&mut self.cleared, now_ms);
        self.cleared.clear();
        if finished {
            if let Some(url) = self.pending_url.take() {
                self.fetch_base_url = url;
            }
            self.phase = Phase::Waiting { due_ms };
            self.drive(now_ms, out);
        } else {
            self.fill_batch(now_ms);
        }
        Ok(())
    }

    pub fn tick(&mut self, now_ms: u64, out: &mut PollOut) {
        if let Phase::Holding {
            cancel_gen,
            deadline_ms,
        } = self.phase
            && deadline_ms <= now_ms
        {
            out.abort.push(NetAbort {
                req_id: self.req_id,
                cancel_gen,
            });
            self.on_timeout(now_ms, out);
            return;
        }
        self.drive(now_ms, out);
    }

    /// Hold deadline, retry delay, or batch window. Empty batch emits no idle timer.
    pub fn next_due_ms(&self) -> Option<u64> {
        match self.phase {
            Phase::Holding { deadline_ms, .. } => Some(deadline_ms),
            Phase::Waiting { due_ms } if !self.blocked() => Some(due_ms),
            Phase::Committing { commit_at_ms, .. } if !self.suspend_blocked() => {
                self.commit_deadline(commit_at_ms)
            }
            Phase::Idle | Phase::Parked | Phase::Waiting { .. } | Phase::Committing { .. } => None,
        }
    }

    fn accept_body<F>(&mut self, body: &[u8], split: F, now_ms: u64, out: &mut PollOut)
    where
        F: FnOnce(&[u8]) -> Result<PollSplit, PollError>,
    {
        let Ok(split) = split(body) else {
            self.on_backoff(now_ms);
            return;
        };
        if let Some(url) = split.next_url.as_deref()
            && !poll_url_rotate_ok(&self.fetch_base_url, url)
        {
            self.on_backoff(now_ms);
            return;
        }
        self.consecutive_timeouts = 0;
        self.backoff_ms = 0;
        self.fetch_timeout_ms = split.fetch_timeout_ms;
        self.pending_url = split
            .next_url
            .filter(|url| url.as_str() != self.fetch_base_url);
        self.pending = split.events.into();
        let delay = self.config.clamp_delay_ms(split.next_delay_ms);
        let due_ms = now_ms.saturating_add(u64::from(delay));
        if self.pending.is_empty() && self.pending_url.is_none() {
            self.phase = Phase::Waiting { due_ms };
            self.drive(now_ms, out);
            return;
        }
        self.phase = Phase::Committing {
            due_ms,
            commit_at_ms: now_ms,
        };
        self.fill_batch(now_ms);
    }

    fn fill_batch(&mut self, now_ms: u64) {
        while let Some(event) = self.pending.pop_front() {
            let bytes = event.len();
            match self.batch.push(event, bytes, now_ms) {
                Ok(_) => {}
                Err(full) => {
                    self.pending.push_front(full.0);
                    break;
                }
            }
        }
    }

    fn needs_flush(&self, now_ms: u64) -> bool {
        self.batch.should_flush(now_ms)
            || (self.batch.flush_deadline_ms().is_none()
                && self.pending.is_empty()
                && self.pending_url.is_some())
    }

    fn commit_deadline(&self, commit_at_ms: u64) -> Option<u64> {
        self.batch
            .flush_deadline_ms()
            .or_else(|| self.pending_url.as_ref().map(|_| commit_at_ms))
    }

    fn blocked(&self) -> bool {
        !self.online || !self.visible || !self.healthy || !self.session_live
    }

    fn suspend_blocked(&self) -> bool {
        !self.visible || !self.session_live
    }

    fn apply_gate(&mut self, now_ms: u64, out: &mut PollOut, set: impl FnOnce(&mut Self)) {
        let was_blocked = self.blocked();
        set(self);
        if was_blocked && !self.blocked() {
            if matches!(self.phase, Phase::Parked) {
                self.phase = Phase::Idle;
                self.consecutive_timeouts = 0;
            }
            if let Phase::Waiting { .. } = self.phase {
                self.phase = Phase::Waiting { due_ms: now_ms };
            }
        }
        self.drive(now_ms, out);
    }

    fn drive(&mut self, now_ms: u64, out: &mut PollOut) {
        if self.blocked() {
            self.abort_holding(out);
            return;
        }
        match self.phase {
            Phase::Idle => self.send(now_ms, out),
            Phase::Waiting { due_ms } if due_ms <= now_ms => self.send(now_ms, out),
            Phase::Holding { .. }
            | Phase::Committing { .. }
            | Phase::Waiting { .. }
            | Phase::Parked => {}
        }
    }

    fn send(&mut self, now_ms: u64, out: &mut PollOut) {
        if self.fetch_base_url.is_empty() {
            return;
        }
        let timeout_ms = self.config.hold_timeout_ms(self.fetch_timeout_ms);
        let cancel_gen = self.cancel.next();
        out.send.push(HttpRequestEffect {
            req_id: self.req_id,
            method: HttpMethod::Get,
            url: self.fetch_base_url.clone(),
            headers: Default::default(),
            body: RequestBody::Bytes(Vec::new()),
            timeout_ms,
            cancel_gen,
            scope: RequestScope::Session,
        });
        self.phase = Phase::Holding {
            cancel_gen,
            deadline_ms: now_ms.saturating_add(u64::from(timeout_ms)),
        };
    }

    fn abort_holding(&mut self, out: &mut PollOut) {
        if let Phase::Holding { cancel_gen, .. } = self.phase {
            out.abort.push(NetAbort {
                req_id: self.req_id,
                cancel_gen,
            });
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

    fn on_backoff(&mut self, now_ms: u64) {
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
    }
}
