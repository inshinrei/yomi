use alloc::vec::Vec;

use yomi_prim::CancelGen;

use crate::stream::{StreamFrame, StreamKey};
use crate::stream_config::StreamConfig;

#[derive(Clone, Copy)]
pub(crate) enum Catch {
    Idle,
    Flight {
        catch_gen: CancelGen,
        deadline_ms: u64,
    },
    Wait {
        due_ms: u64,
    },
}

pub(crate) struct Slot {
    pub key: StreamKey,
    pub applied: u64,
    pub delivered: Option<u64>,
    pub pending: Vec<StreamFrame>,
    pub pending_bytes: usize,
    pub catch: Catch,
    pub catch_backoff_ms: u32,
    pub resync: Option<CancelGen>,
}

pub(crate) enum Ingest {
    Held,
    Overflow,
}

impl Slot {
    pub fn new(key: StreamKey) -> Self {
        Self {
            key,
            applied: 0,
            delivered: None,
            pending: Vec::new(),
            pending_bytes: 0,
            catch: Catch::Idle,
            catch_backoff_ms: 0,
            resync: None,
        }
    }

    pub fn restore(&mut self, seq: u64) {
        self.applied = seq;
        self.delivered = Some(seq);
        self.clear_pending();
        self.catch = Catch::Idle;
        self.resync = None;
        self.catch_backoff_ms = 0;
    }

    pub fn ack(&mut self, seq: u64) {
        let Some(delivered) = self.delivered else {
            return;
        };
        if seq > self.applied && seq <= delivered {
            self.applied = seq;
        }
    }

    pub fn ingest(
        &mut self,
        frame: StreamFrame,
        config: StreamConfig,
        deliver: &mut Vec<StreamFrame>,
    ) -> Ingest {
        if self.resync.is_some() {
            return Ingest::Held;
        }
        if self.delivered == Some(u64::MAX) {
            return if frame.seq == u64::MAX {
                Ingest::Held
            } else {
                Ingest::Overflow
            };
        }
        if self.is_stale(frame.seq) || self.pending.iter().any(|held| held.seq == frame.seq) {
            return Ingest::Held;
        }
        match self.next_seq() {
            None => {
                self.delivered = Some(frame.seq);
                deliver.push(frame);
                self.drain(deliver);
                Ingest::Held
            }
            Some(next) if frame.seq == next => {
                self.delivered = Some(frame.seq);
                deliver.push(frame);
                self.drain(deliver);
                Ingest::Held
            }
            Some(_) => self.hold(frame, config),
        }
    }

    pub fn gap_range(&self) -> Option<(u64, u64)> {
        if self.resync.is_some() || self.pending.is_empty() {
            return None;
        }
        let next = self.next_seq()?;
        let first = self.pending.iter().map(|frame| frame.seq).min()?;
        if first <= next {
            return None;
        }
        Some((next, first - 1))
    }

    pub fn clear_pending(&mut self) {
        self.pending.clear();
        self.pending_bytes = 0;
    }

    pub fn finish_resync(&mut self, checkpoint: u64) {
        self.applied = checkpoint;
        self.delivered = Some(checkpoint);
        self.clear_pending();
        self.catch = Catch::Idle;
        self.resync = None;
        self.catch_backoff_ms = 0;
    }

    fn next_seq(&self) -> Option<u64> {
        match self.delivered {
            Some(u64::MAX) | None => None,
            Some(seq) => Some(seq + 1),
        }
    }

    fn is_stale(&self, seq: u64) -> bool {
        self.delivered.is_some_and(|delivered| seq <= delivered)
    }

    fn hold(&mut self, frame: StreamFrame, config: StreamConfig) -> Ingest {
        let bytes = frame.bytes.len();
        let frames = self.pending.len().saturating_add(1);
        let total = self.pending_bytes.saturating_add(bytes);
        if frames > usize::from(config.gap_frames) || total > config.gap_bytes as usize {
            return Ingest::Overflow;
        }
        self.pending_bytes = total;
        self.pending.push(frame);
        Ingest::Held
    }

    fn drain(&mut self, deliver: &mut Vec<StreamFrame>) {
        loop {
            let Some(next) = self.next_seq() else {
                return;
            };
            let Some(index) = self.pending.iter().position(|frame| frame.seq == next) else {
                return;
            };
            let frame = self.pending.swap_remove(index);
            self.pending_bytes = self.pending_bytes.saturating_sub(frame.bytes.len());
            self.delivered = Some(frame.seq);
            deliver.push(frame);
        }
    }
}

pub(crate) fn step_backoff(current: u32, base: u32, max: u32) -> u32 {
    if current == 0 {
        base
    } else {
        current.saturating_mul(2).min(max)
    }
}
