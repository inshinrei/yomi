use alloc::collections::VecDeque;
use alloc::vec::Vec;

use compact_str::CompactString;
use smallvec::SmallVec;
use yomi_prim::{BatchingQueue, CancelGen};

use crate::poll::{PollBatch, PollError, PollOut, PollSplit};
use crate::poll_config::{BATCH_BYTES, BATCH_ITEMS, BATCH_WINDOW_MS, PollConfig};
use crate::poll_url::{cred_query_ok, poll_url_ok, poll_url_rotate_ok, strip_cred_query};
use crate::types::{
    ApiHealth, HostOutcome, HostResult, HttpMethod, HttpRequestEffect, NetAbort, RequestBody,
    RequestScope,
};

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
        retry_at_ms: Option<u64>,
    },
    Waiting {
        due_ms: u64,
    },
    Parked,
}

/// One long-poll loop. Only one request is outstanding.
///
/// The persisted URL is a cursor without session secrets. The host attaches
/// credentials when it executes [`HttpRequestEffect`]. Declared credential
/// query names are stripped before compare, store, or send. This machine emits
/// its own effect and does not submit through [`crate::NetMachine`], so a hold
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
    url_stored: bool,
    phase: Phase,
    cancel: CancelGen,
    cred_query: SmallVec<[CompactString; 4]>,
    batch: BatchingQueue<Vec<u8>>,
    pending: VecDeque<Vec<u8>>,
    pending_url: Option<CompactString>,
}

impl LongPollMachine {
    pub fn new(req_id: u64, config: PollConfig, cred_query: &[&str]) -> Result<Self, PollError> {
        if !cred_query_ok(cred_query) {
            return Err(PollError::Url);
        }
        Ok(Self {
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
            url_stored: false,
            phase: Phase::Idle,
            cancel: CancelGen::default(),
            cred_query: cred_query
                .iter()
                .copied()
                .map(CompactString::from)
                .collect(),
            batch: BatchingQueue::new(BATCH_ITEMS, BATCH_BYTES, BATCH_WINDOW_MS),
            pending: VecDeque::new(),
            pending_url: None,
        })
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

    /// Restore a cursor while idle, then start if ready. The restored URL is
    /// not treated as stored until the next committed response writes it.
    pub fn restore_url(
        &mut self,
        url: &str,
        now_ms: u64,
        out: &mut PollOut,
    ) -> Result<(), PollError> {
        if !matches!(self.phase, Phase::Idle) {
            return Err(PollError::Busy);
        }
        let url = self.clean_url(url)?;
        self.fetch_base_url = url;
        self.url_stored = false;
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

    /// Drop queued events, abort the outstanding request, and clear the in-memory cursor.
    /// The host clears the stored row with [`yomi_storage::StorageTx::clear_poll_url`].
    pub fn reset_session(&mut self, out: &mut PollOut) {
        self.session_live = false;
        self.abort_holding(out);
        self.batch.shutdown_discard();
        self.pending.clear();
        self.pending_url = None;
        self.fetch_base_url = CompactString::new("");
        self.fetch_timeout_ms = 0;
        self.url_stored = false;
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
    ///
    /// The commit closure must call [`PollBatch::write_cursor`] inside the same
    /// transaction that applies the batch events.
    pub fn flush<E, F>(&mut self, now_ms: u64, out: &mut PollOut, commit: F) -> Result<(), E>
    where
        F: FnOnce(&PollBatch<'_>) -> Result<(), E>,
    {
        let Phase::Committing { due_ms, .. } = self.phase else {
            return Ok(());
        };
        if self.suspend_blocked() || !self.flush_ready(now_ms) {
            return Ok(());
        }
        let cursor = self.commit_cursor().map(CompactString::from);
        let batch = PollBatch {
            events: self.batch.make_contiguous(),
            cursor: cursor.as_deref(),
        };
        if let Err(err) = commit(&batch) {
            self.note_commit_backoff(now_ms);
            return Err(err);
        }
        self.backoff_ms = 0;
        let finished = self.pending.is_empty();
        self.batch.discard_batch(now_ms);
        if finished {
            if let Some(url) = self.pending_url.take() {
                self.fetch_base_url = url;
            }
            self.url_stored = true;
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
            Phase::Committing { .. } if !self.suspend_blocked() => self.commit_due_ms(),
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
        let next_url = match split.next_url.as_deref() {
            Some(url) => match self.clean_url(url) {
                Ok(url) if poll_url_rotate_ok(&self.fetch_base_url, &url) => Some(url),
                _ => {
                    self.on_backoff(now_ms);
                    return;
                }
            },
            None => None,
        };
        self.consecutive_timeouts = 0;
        self.backoff_ms = 0;
        self.fetch_timeout_ms = split.fetch_timeout_ms;
        self.pending_url = next_url.filter(|url| url.as_str() != self.fetch_base_url);
        self.pending = split.events.into();
        let delay = self.config.clamp_delay_ms(split.next_delay_ms);
        let due_ms = now_ms.saturating_add(u64::from(delay));
        if self.pending.is_empty() && self.commit_cursor().is_none() {
            self.phase = Phase::Waiting { due_ms };
            self.drive(now_ms, out);
            return;
        }
        self.phase = Phase::Committing {
            due_ms,
            commit_at_ms: now_ms,
            retry_at_ms: None,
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

    fn commit_cursor(&self) -> Option<&str> {
        if !self.pending.is_empty() {
            None
        } else if let Some(url) = self.pending_url.as_deref() {
            Some(url)
        } else if !self.url_stored && !self.fetch_base_url.is_empty() {
            Some(self.fetch_base_url.as_str())
        } else {
            None
        }
    }

    fn commit_due_ms(&self) -> Option<u64> {
        let Phase::Committing {
            commit_at_ms,
            retry_at_ms,
            ..
        } = self.phase
        else {
            return None;
        };
        if let Some(retry_at_ms) = retry_at_ms {
            return Some(retry_at_ms);
        }
        self.batch
            .flush_deadline_ms()
            .or_else(|| self.commit_cursor().is_some().then_some(commit_at_ms))
    }

    fn flush_ready(&self, now_ms: u64) -> bool {
        self.commit_due_ms().is_some_and(|due| now_ms >= due)
    }

    fn note_commit_backoff(&mut self, now_ms: u64) {
        self.backoff_ms = if self.backoff_ms == 0 {
            self.config.backoff_base_ms
        } else {
            self.backoff_ms
                .saturating_mul(2)
                .min(self.config.backoff_max_ms)
        };
        if let Phase::Committing { retry_at_ms, .. } = &mut self.phase {
            *retry_at_ms = Some(now_ms.saturating_add(u64::from(self.backoff_ms)));
        }
    }

    fn clean_url(&self, url: &str) -> Result<CompactString, PollError> {
        if !poll_url_ok(url) {
            return Err(PollError::Url);
        }
        let stripped = strip_cred_query(url, &self.cred_query);
        if poll_url_ok(&stripped) {
            Ok(stripped)
        } else {
            Err(PollError::Url)
        }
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
