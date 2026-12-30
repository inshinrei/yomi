use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::CancelGen;

use crate::poll_url::stream_url_ok;
use crate::stream::{StreamCmd, StreamError, StreamKey, StreamKind, StreamOut};
use crate::stream_config::StreamConfig;
use crate::stream_gap::{Budget, FlightKind, Slot, Sync, step_backoff};
use crate::types::ApiHealth;

#[derive(Clone, Copy)]
pub(crate) enum Phase {
    Paused,
    Connecting { deadline_ms: u64 },
    Open { due_ms: u64, awaiting_pong: bool },
    Backoff { due_ms: u64 },
}

/// Pure WebSocket/SSE machine. Time enters as caller arguments.
///
/// Delivery contract: in-order frames leave on [`StreamOut::deliver`]. The
/// caller commits each delivered frame together with its seq and restores that
/// seq with [`Self::restore_applied`] after a restart. A live reconnect keeps
/// the last delivered seq and issues an open-ended catch-up. This crate stores
/// no cursor table.
pub struct StreamMachine {
    pub(crate) config: StreamConfig,
    pub(crate) kind: StreamKind,
    url: CompactString,
    online: bool,
    paused: bool,
    healthy: bool,
    session_live: bool,
    pub(crate) phase: Phase,
    pub(crate) cancel: CancelGen,
    pub(crate) catch: CancelGen,
    backoff_ms: u32,
    pub(crate) slots: Vec<Slot>,
    pub(crate) budget: Budget,
}

impl StreamMachine {
    pub fn new(kind: StreamKind, config: StreamConfig) -> Self {
        Self {
            config: config.clamped(),
            kind,
            url: CompactString::new(""),
            online: false,
            paused: false,
            healthy: true,
            session_live: false,
            phase: Phase::Paused,
            cancel: CancelGen::default(),
            catch: CancelGen::default(),
            backoff_ms: 0,
            slots: Vec::new(),
            budget: Budget {
                frames: 0,
                bytes: 0,
            },
        }
    }

    pub fn set_url(
        &mut self,
        url: &str,
        now_ms: u64,
        out: &mut StreamOut,
    ) -> Result<(), StreamError> {
        if !stream_url_ok(self.kind, url) {
            return Err(StreamError::Url);
        }
        if self.url.as_str() == url {
            return Ok(());
        }
        let live = matches!(self.phase, Phase::Connecting { .. } | Phase::Open { .. });
        if live {
            self.close_live(out);
        }
        self.url = CompactString::from(url);
        self.drive(now_ms, out);
        Ok(())
    }

    pub fn add_stream(
        &mut self,
        stream: StreamKey,
        start: Option<u64>,
        now_ms: u64,
        out: &mut StreamOut,
    ) -> Result<(), StreamError> {
        if self.slots.iter().any(|slot| slot.key == stream) {
            return Err(StreamError::Duplicate);
        }
        if self.slots.len() >= usize::from(self.config.max_streams) {
            return Err(StreamError::Full);
        }
        self.slots.push(Slot::new(stream, start));
        if matches!(self.phase, Phase::Open { .. }) {
            let index = self.slots.len() - 1;
            self.issue_slot(index, now_ms, out);
        }
        Ok(())
    }

    pub fn remove_stream(&mut self, stream: StreamKey) {
        if let Some(index) = self.slot_index(stream) {
            self.slots[index].clear_pending(&mut self.budget);
            self.slots.swap_remove(index);
        }
    }

    pub fn restore_applied(
        &mut self,
        stream: StreamKey,
        seq: u64,
        now_ms: u64,
        out: &mut StreamOut,
    ) -> Result<(), StreamError> {
        let Some(index) = self.slot_index(stream) else {
            return Err(StreamError::Unknown);
        };
        self.slots[index].restore(seq, &mut self.budget);
        if matches!(self.phase, Phase::Open { .. }) {
            self.issue_slot(index, now_ms, out);
        }
        Ok(())
    }

    pub fn set_online(&mut self, online: bool, now_ms: u64, out: &mut StreamOut) {
        self.online = online;
        self.drive(now_ms, out);
    }

    pub fn set_session_live(&mut self, live: bool, now_ms: u64, out: &mut StreamOut) {
        self.session_live = live;
        self.drive(now_ms, out);
    }

    pub fn set_health(&mut self, health: ApiHealth, now_ms: u64, out: &mut StreamOut) {
        self.healthy = matches!(health, ApiHealth::Available);
        self.drive(now_ms, out);
    }

    /// Pause for the iOS suspend barrier. Closes the connection.
    pub fn set_paused(&mut self, paused: bool, now_ms: u64, out: &mut StreamOut) {
        self.paused = paused;
        self.drive(now_ms, out);
    }

    pub fn paused(&self) -> bool {
        self.blocked()
    }

    /// Drop every stream cursor, buffered frame, and outstanding sync.
    pub fn reset_session(&mut self, out: &mut StreamOut) {
        self.session_live = false;
        self.close_live(out);
        self.slots.clear();
        self.budget = Budget {
            frames: 0,
            bytes: 0,
        };
        self.backoff_ms = 0;
        self.phase = Phase::Paused;
    }

    pub fn on_connected(&mut self, cancel_gen: CancelGen, now_ms: u64, out: &mut StreamOut) {
        if !self.live_gen(cancel_gen) || !matches!(self.phase, Phase::Connecting { .. }) {
            return;
        }
        self.phase = Phase::Open {
            due_ms: now_ms.saturating_add(u64::from(self.open_wait_ms())),
            awaiting_pong: false,
        };
        for slot in &mut self.slots {
            if slot.delivered.is_some() && !slot.in_resync() {
                slot.need_open = true;
            }
        }
        self.issue_gaps(now_ms, out);
    }

    pub fn on_closed(&mut self, cancel_gen: CancelGen, now_ms: u64, out: &mut StreamOut) {
        if !self.live_gen(cancel_gen) {
            return;
        }
        if matches!(self.phase, Phase::Connecting { .. } | Phase::Open { .. }) {
            self.drop_conn();
            self.enter_backoff(now_ms);
            self.drive(now_ms, out);
        }
    }

    /// SSE keepalive. Any received frame also refreshes idle liveness.
    pub fn on_keepalive(&mut self, cancel_gen: CancelGen, now_ms: u64) {
        if self.live_gen(cancel_gen) && matches!(self.kind, StreamKind::Sse) {
            self.prove_live();
            self.note_rx(now_ms);
        }
    }

    /// WebSocket heartbeat reply.
    pub fn on_heartbeat(&mut self, cancel_gen: CancelGen, now_ms: u64) {
        if !self.live_gen(cancel_gen) {
            return;
        }
        if let Phase::Open { awaiting_pong, .. } = self.phase
            && awaiting_pong
            && matches!(self.kind, StreamKind::WebSocket)
        {
            self.prove_live();
            self.phase = Phase::Open {
                due_ms: now_ms.saturating_add(u64::from(self.config.heartbeat_interval_ms)),
                awaiting_pong: false,
            };
        }
    }

    pub fn tick(&mut self, now_ms: u64, out: &mut StreamOut) {
        if self.blocked() {
            return;
        }
        match self.phase {
            Phase::Connecting { deadline_ms } if deadline_ms <= now_ms => {
                self.close_live(out);
                self.enter_backoff(now_ms);
            }
            Phase::Open {
                due_ms,
                awaiting_pong,
            } if due_ms <= now_ms => {
                if matches!(self.kind, StreamKind::WebSocket) && !awaiting_pong {
                    out.cmd.push(StreamCmd::Heartbeat {
                        cancel_gen: self.cancel,
                    });
                    self.phase = Phase::Open {
                        due_ms: now_ms.saturating_add(u64::from(self.config.heartbeat_timeout_ms)),
                        awaiting_pong: true,
                    };
                } else {
                    self.close_live(out);
                    self.enter_backoff(now_ms);
                }
            }
            Phase::Backoff { due_ms } if due_ms <= now_ms => {
                self.phase = Phase::Paused;
            }
            _ => {}
        }
        self.expire_sync(now_ms);
        self.drive(now_ms, out);
    }

    /// Connect, heartbeat, idle, backoff, or sync deadline. Paused emits none.
    pub fn next_due_ms(&self) -> Option<u64> {
        if self.blocked() {
            return None;
        }
        let conn = match self.phase {
            Phase::Connecting { deadline_ms } => Some(deadline_ms),
            Phase::Open { due_ms, .. } => Some(due_ms),
            Phase::Backoff { due_ms } => Some(due_ms),
            Phase::Paused => None,
        };
        if !matches!(self.phase, Phase::Open { .. }) {
            return conn;
        }
        let sync = self.slots.iter().filter_map(|slot| match slot.sync {
            Sync::Flight { deadline_ms, .. } => Some(deadline_ms),
            Sync::Wait { due_ms, .. } => Some(due_ms),
            Sync::Idle => None,
        });
        conn.into_iter().chain(sync).min()
    }

    pub(crate) fn slot_index(&self, key: StreamKey) -> Option<usize> {
        self.slots.iter().position(|slot| slot.key == key)
    }

    pub(crate) fn blocked(&self) -> bool {
        !self.online || self.paused || !self.healthy || !self.session_live
    }

    pub(crate) fn live_gen(&self, cancel_gen: CancelGen) -> bool {
        cancel_gen.is_current(self.cancel)
    }

    pub(crate) fn prove_live(&mut self) {
        self.backoff_ms = 0;
    }

    fn open_wait_ms(&self) -> u32 {
        match self.kind {
            StreamKind::WebSocket => self.config.heartbeat_interval_ms,
            StreamKind::Sse => self.config.idle_timeout_ms,
        }
    }

    pub(crate) fn note_rx(&mut self, now_ms: u64) {
        if matches!(self.kind, StreamKind::Sse)
            && let Phase::Open { .. } = self.phase
        {
            self.phase = Phase::Open {
                due_ms: now_ms.saturating_add(u64::from(self.config.idle_timeout_ms)),
                awaiting_pong: false,
            };
        }
    }

    pub(crate) fn drive(&mut self, now_ms: u64, out: &mut StreamOut) {
        if self.blocked() {
            self.close_live(out);
            self.phase = Phase::Paused;
            return;
        }
        if self.url.is_empty() {
            return;
        }
        match self.phase {
            Phase::Paused => self.connect(now_ms, out),
            Phase::Backoff { due_ms } if due_ms <= now_ms => self.connect(now_ms, out),
            Phase::Open { .. } => self.issue_gaps(now_ms, out),
            Phase::Connecting { .. } | Phase::Backoff { .. } => {}
        }
    }

    fn connect(&mut self, now_ms: u64, out: &mut StreamOut) {
        let cancel_gen = self.cancel.next();
        out.cmd.push(StreamCmd::Connect {
            kind: self.kind,
            url: self.url.clone(),
            cancel_gen,
            timeout_ms: self.config.connect_timeout_ms,
        });
        self.phase = Phase::Connecting {
            deadline_ms: now_ms.saturating_add(u64::from(self.config.connect_timeout_ms)),
        };
    }

    fn close_live(&mut self, out: &mut StreamOut) {
        if matches!(self.phase, Phase::Connecting { .. } | Phase::Open { .. }) {
            out.cmd.push(StreamCmd::Close {
                cancel_gen: self.cancel,
            });
            self.drop_conn();
        }
        self.phase = Phase::Paused;
    }

    fn drop_conn(&mut self) {
        self.cancel.next();
        for slot in &mut self.slots {
            if let Sync::Flight { kind, .. } | Sync::Wait { kind, .. } = slot.sync {
                slot.sync = Sync::Wait { due_ms: 0, kind };
            }
        }
    }

    fn enter_backoff(&mut self, now_ms: u64) {
        self.backoff_ms = step_backoff(
            self.backoff_ms,
            self.config.backoff_base_ms,
            self.config.backoff_max_ms,
        );
        self.phase = Phase::Backoff {
            due_ms: now_ms.saturating_add(u64::from(self.backoff_ms)),
        };
    }
}

impl StreamMachine {
    pub(crate) fn park_sync(&mut self, index: usize, now_ms: u64, kind: FlightKind) {
        self.slots[index].sync_backoff_ms = step_backoff(
            self.slots[index].sync_backoff_ms,
            self.config.backoff_base_ms,
            self.config.backoff_max_ms,
        );
        self.slots[index].sync = Sync::Wait {
            due_ms: now_ms.saturating_add(u64::from(self.slots[index].sync_backoff_ms)),
            kind,
        };
    }
}
