use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::CancelGen;

use crate::poll_url::poll_url_ok;
use crate::stream::{StreamCmd, StreamError, StreamKey, StreamKind, StreamOut};
use crate::stream_config::StreamConfig;
use crate::stream_gap::{Catch, Slot, step_backoff};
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
/// caller applies them, then [`Self::ack_applied`]. A live reconnect keeps the
/// last delivered seq and catch-up fills frames missed while the socket was
/// down. After a restart the caller [`Self::restore_applied`] from the last
/// committed seq. Delivered-but-unacked frames can be handed out again; the
/// caller treats seq as idempotent. This crate stores no cursor table.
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
        }
    }

    pub fn set_url(
        &mut self,
        url: &str,
        now_ms: u64,
        out: &mut StreamOut,
    ) -> Result<(), StreamError> {
        if !poll_url_ok(url) {
            return Err(StreamError::Url);
        }
        self.url = CompactString::from(url);
        self.drive(now_ms, out);
        Ok(())
    }

    pub fn restore_applied(
        &mut self,
        stream: StreamKey,
        seq: u64,
        now_ms: u64,
        out: &mut StreamOut,
    ) -> Result<(), StreamError> {
        let slot = self.slot_mut(stream)?;
        slot.restore(seq);
        self.drive(now_ms, out);
        Ok(())
    }

    pub fn ack_applied(&mut self, stream: StreamKey, seq: u64) {
        if let Some(slot) = self.slots.iter_mut().find(|slot| slot.key == stream) {
            slot.ack(seq);
        }
    }

    pub fn applied_seq(&self, stream: StreamKey) -> Option<u64> {
        self.slots
            .iter()
            .find(|slot| slot.key == stream)
            .map(|slot| slot.applied)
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

    /// Drop every stream cursor, buffered frame, and outstanding catch-up.
    pub fn reset_session(&mut self, out: &mut StreamOut) {
        self.session_live = false;
        self.close_live(out);
        self.slots.clear();
        self.backoff_ms = 0;
        self.phase = Phase::Paused;
    }

    pub fn on_connected(&mut self, cancel_gen: CancelGen, now_ms: u64, out: &mut StreamOut) {
        if !self.live_gen(cancel_gen) || !matches!(self.phase, Phase::Connecting { .. }) {
            return;
        }
        self.backoff_ms = 0;
        self.phase = Phase::Open {
            due_ms: now_ms.saturating_add(u64::from(self.open_wait_ms())),
            awaiting_pong: false,
        };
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
        self.expire_catch(now_ms);
        self.drive(now_ms, out);
    }

    /// Connect, heartbeat, idle, backoff, or catch-up deadline. Paused emits none.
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
        let catch = self.slots.iter().filter_map(|slot| match slot.catch {
            Catch::Flight { deadline_ms, .. } => Some(deadline_ms),
            Catch::Wait { due_ms, .. } => Some(due_ms),
            Catch::Idle => None,
        });
        conn.into_iter().chain(catch).min()
    }

    pub(crate) fn slot_mut(&mut self, key: StreamKey) -> Result<&mut Slot, StreamError> {
        if let Some(index) = self.slots.iter().position(|slot| slot.key == key) {
            return Ok(&mut self.slots[index]);
        }
        if self.slots.len() >= usize::from(self.config.max_streams) {
            return Err(StreamError::Full);
        }
        self.slots.push(Slot::new(key));
        let last = self.slots.len() - 1;
        Ok(&mut self.slots[last])
    }

    pub(crate) fn blocked(&self) -> bool {
        !self.online || self.paused || !self.healthy || !self.session_live
    }

    pub(crate) fn live_gen(&self, cancel_gen: CancelGen) -> bool {
        cancel_gen.is_current(self.cancel)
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
            slot.catch = Catch::Idle;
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
