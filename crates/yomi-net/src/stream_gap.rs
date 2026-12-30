use alloc::vec::Vec;

use yomi_prim::CancelGen;

use crate::stream::{GAP_BYTE_CAP, GAP_FRAME_CAP, StreamFrame, StreamKey, StreamOut};
use crate::stream_machine::StreamMachine;

#[derive(Clone, Copy)]
pub(crate) enum Sync {
    Idle,
    Flight {
        catch_gen: CancelGen,
        deadline_ms: u64,
        kind: FlightKind,
    },
    Wait {
        due_ms: u64,
        kind: FlightKind,
    },
}

#[derive(Clone, Copy)]
pub(crate) enum FlightKind {
    CatchUp { open: bool },
    Resync,
}

pub(crate) struct Slot {
    pub key: StreamKey,
    pub delivered: Option<u64>,
    pub pending: Vec<StreamFrame>,
    pub pending_bytes: usize,
    pub sync: Sync,
    pub sync_backoff_ms: u32,
    pub need_open: bool,
    pub dropped: bool,
}

pub(crate) enum Ingest {
    Held,
    Overflow(StreamFrame),
    Exhausted,
}

pub(crate) struct Budget {
    pub frames: usize,
    pub bytes: usize,
}

impl Slot {
    pub fn new(key: StreamKey, start: Option<u64>) -> Self {
        Self {
            key,
            delivered: start,
            pending: Vec::new(),
            pending_bytes: 0,
            sync: Sync::Idle,
            sync_backoff_ms: 0,
            need_open: start.is_some(),
            dropped: false,
        }
    }

    pub fn restore(&mut self, seq: u64, budget: &mut Budget) {
        self.delivered = Some(seq);
        self.clear_pending(budget);
        self.sync = Sync::Idle;
        self.sync_backoff_ms = 0;
        self.need_open = true;
        self.dropped = false;
    }

    pub fn ingest_live(
        &mut self,
        frame: StreamFrame,
        budget: &mut Budget,
        deliver: &mut Vec<StreamFrame>,
    ) -> Ingest {
        if self.exhausted(frame.seq) {
            return Ingest::Exhausted;
        }
        if self.holds_live() {
            return self.hold(frame, budget);
        }
        self.ingest(frame, budget, deliver)
    }

    pub fn ingest(
        &mut self,
        frame: StreamFrame,
        budget: &mut Budget,
        deliver: &mut Vec<StreamFrame>,
    ) -> Ingest {
        if self.exhausted(frame.seq) {
            return Ingest::Exhausted;
        }
        if self.delivered == Some(u64::MAX) {
            return Ingest::Held;
        }
        if self.is_stale(frame.seq) || self.pending.iter().any(|held| held.seq == frame.seq) {
            return Ingest::Held;
        }
        match self.next_seq() {
            None => {
                self.delivered = Some(frame.seq);
                deliver.push(frame);
                self.drain(budget, deliver);
                Ingest::Held
            }
            Some(next) if frame.seq == next => {
                self.delivered = Some(frame.seq);
                deliver.push(frame);
                self.drain(budget, deliver);
                Ingest::Held
            }
            Some(_) => self.hold(frame, budget),
        }
    }

    pub fn gap_range(&self) -> Option<(u64, u64)> {
        if self.pending.is_empty() {
            return None;
        }
        let next = self.next_seq()?;
        let first = self.pending.iter().map(|frame| frame.seq).min()?;
        if first <= next {
            return None;
        }
        Some((next, first - 1))
    }

    pub fn open_from(&self) -> Option<u64> {
        self.next_seq()
    }

    pub fn finish_resync(
        &mut self,
        checkpoint: u64,
        budget: &mut Budget,
        deliver: &mut Vec<StreamFrame>,
    ) {
        self.delivered = Some(checkpoint);
        self.drop_through(checkpoint, budget);
        self.sync = Sync::Idle;
        self.sync_backoff_ms = 0;
        self.need_open = self.dropped;
        self.dropped = false;
        self.drain(budget, deliver);
    }

    pub fn clear_pending(&mut self, budget: &mut Budget) {
        budget.frames = budget.frames.saturating_sub(self.pending.len());
        budget.bytes = budget.bytes.saturating_sub(self.pending_bytes);
        self.pending.clear();
        self.pending_bytes = 0;
    }

    pub fn holds_live(&self) -> bool {
        matches!(
            self.sync,
            Sync::Flight {
                kind: FlightKind::CatchUp { open: true } | FlightKind::Resync,
                ..
            } | Sync::Wait {
                kind: FlightKind::CatchUp { open: true } | FlightKind::Resync,
                ..
            }
        )
    }

    pub fn in_resync(&self) -> bool {
        matches!(
            self.sync,
            Sync::Flight {
                kind: FlightKind::Resync,
                ..
            } | Sync::Wait {
                kind: FlightKind::Resync,
                ..
            }
        )
    }

    fn exhausted(&self, seq: u64) -> bool {
        self.delivered == Some(u64::MAX) && seq != u64::MAX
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

    fn hold(&mut self, frame: StreamFrame, budget: &mut Budget) -> Ingest {
        if self.is_stale(frame.seq) || self.pending.iter().any(|held| held.seq == frame.seq) {
            return Ingest::Held;
        }
        let bytes = frame.bytes.len();
        if budget.frames.saturating_add(1) > GAP_FRAME_CAP
            || budget.bytes.saturating_add(bytes) > GAP_BYTE_CAP
        {
            return Ingest::Overflow(frame);
        }
        budget.frames += 1;
        budget.bytes += bytes;
        self.pending_bytes += bytes;
        self.pending.push(frame);
        Ingest::Held
    }

    pub fn drain(&mut self, budget: &mut Budget, deliver: &mut Vec<StreamFrame>) {
        loop {
            let Some(next) = self.next_seq() else {
                return;
            };
            let Some(index) = self.pending.iter().position(|frame| frame.seq == next) else {
                return;
            };
            let frame = self.pending.swap_remove(index);
            budget.frames = budget.frames.saturating_sub(1);
            budget.bytes = budget.bytes.saturating_sub(frame.bytes.len());
            self.pending_bytes = self.pending_bytes.saturating_sub(frame.bytes.len());
            self.delivered = Some(frame.seq);
            deliver.push(frame);
        }
    }

    fn drop_through(&mut self, checkpoint: u64, budget: &mut Budget) {
        let mut index = 0;
        while index < self.pending.len() {
            if self.pending[index].seq <= checkpoint {
                let frame = self.pending.swap_remove(index);
                budget.frames = budget.frames.saturating_sub(1);
                budget.bytes = budget.bytes.saturating_sub(frame.bytes.len());
                self.pending_bytes = self.pending_bytes.saturating_sub(frame.bytes.len());
            } else {
                index += 1;
            }
        }
    }
}

impl StreamMachine {
    pub(crate) fn on_overflow(
        &mut self,
        index: usize,
        frame: StreamFrame,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        if frame.bytes.len() > GAP_BYTE_CAP {
            self.evict_for_resync(index, now_ms, out);
            return;
        }
        let mut frame = frame;
        loop {
            let by_bytes = self.budget.bytes.saturating_add(frame.bytes.len()) > GAP_BYTE_CAP;
            let Some(victim) = self.largest_holder(by_bytes) else {
                self.evict_for_resync(index, now_ms, out);
                return;
            };
            if victim == index {
                self.evict_for_resync(index, now_ms, out);
                return;
            }
            self.evict_for_resync(victim, now_ms, out);
            match self.slots[index].hold(frame, &mut self.budget) {
                Ingest::Held => return,
                Ingest::Overflow(held) => frame = held,
                Ingest::Exhausted => {
                    self.evict_for_resync(index, now_ms, out);
                    return;
                }
            }
        }
    }

    pub(crate) fn evict_for_resync(&mut self, index: usize, now_ms: u64, out: &mut StreamOut) {
        self.slots[index].dropped = true;
        self.slots[index].clear_pending(&mut self.budget);
        if self.slots[index].in_resync() {
            return;
        }
        self.start_resync(index, now_ms, out);
    }

    fn largest_holder(&self, by_bytes: bool) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.pending.is_empty())
            .max_by_key(|(_, slot)| {
                if by_bytes {
                    (slot.pending_bytes, slot.pending.len())
                } else {
                    (slot.pending.len(), slot.pending_bytes)
                }
            })
            .map(|(index, _)| index)
    }
}

pub(crate) fn step_backoff(current: u32, base: u32, max: u32) -> u32 {
    if current == 0 {
        base
    } else {
        current.saturating_mul(2).min(max)
    }
}
