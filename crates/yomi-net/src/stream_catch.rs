use alloc::vec::Vec;

use yomi_prim::CancelGen;

use crate::stream::{StreamFrame, StreamKey, StreamOut, StreamSync};
use crate::stream_gap::{FlightKind, Ingest, Sync, step_backoff};
use crate::stream_machine::{Phase, StreamMachine};

impl StreamMachine {
    pub fn on_frame(
        &mut self,
        cancel_gen: CancelGen,
        stream: StreamKey,
        seq: u64,
        bytes: Vec<u8>,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        if !self.live_gen(cancel_gen) || !matches!(self.phase, Phase::Open { .. }) {
            return;
        }
        let Some(index) = self.slot_index(stream) else {
            return;
        };
        self.prove_live();
        self.note_rx(now_ms);
        match self.slots[index].ingest_live(
            StreamFrame { stream, seq, bytes },
            &mut self.budget,
            &mut out.deliver,
        ) {
            Ingest::Held => {}
            Ingest::Overflow(frame) => self.on_overflow(index, frame, now_ms, out),
        }
        self.issue_slot(index, now_ms, out);
    }

    pub fn on_catch_up(
        &mut self,
        catch_gen: CancelGen,
        stream: StreamKey,
        mut frames: Vec<(u64, Vec<u8>)>,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        let Some(index) = self.slot_index(stream) else {
            return;
        };
        let Sync::Flight {
            catch_gen: live,
            kind: FlightKind::CatchUp { open },
            ..
        } = self.slots[index].sync
        else {
            return;
        };
        if !catch_gen.is_current(live) {
            return;
        }
        self.slots[index].sync = Sync::Idle;
        if frames.is_empty() {
            if open {
                self.slots[index].sync_backoff_ms = 0;
                self.slots[index].need_open = false;
                self.slots[index].drain(&mut self.budget, &mut out.deliver);
                self.issue_slot(index, now_ms, out);
            } else {
                self.park_sync(index, now_ms, FlightKind::CatchUp { open: false });
            }
            return;
        }
        frames.sort_by_key(|(seq, _)| *seq);
        let before = self.slots[index].delivered;
        for (seq, bytes) in frames {
            match self.slots[index].ingest(
                StreamFrame { stream, seq, bytes },
                &mut self.budget,
                &mut out.deliver,
            ) {
                Ingest::Held => {}
                Ingest::Overflow(frame) => {
                    self.on_overflow(index, frame, now_ms, out);
                    return;
                }
            }
        }
        self.slots[index].drain(&mut self.budget, &mut out.deliver);
        if self.slots[index].delivered == before {
            self.park_sync(index, now_ms, FlightKind::CatchUp { open });
            return;
        }
        self.slots[index].sync_backoff_ms = 0;
        self.issue_slot(index, now_ms, out);
    }

    pub fn on_catch_up_failed(
        &mut self,
        catch_gen: CancelGen,
        stream: StreamKey,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        self.fail_flight(catch_gen, stream, now_ms, out, false);
    }

    pub fn on_resync(
        &mut self,
        catch_gen: CancelGen,
        stream: StreamKey,
        checkpoint: u64,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        if self.blocked() || !matches!(self.phase, Phase::Open { .. }) {
            return;
        }
        let Some(index) = self.slot_index(stream) else {
            return;
        };
        if !matches!(
            self.slots[index].sync,
            Sync::Flight {
                catch_gen: live,
                kind: FlightKind::Resync,
                ..
            } if catch_gen.is_current(live)
        ) {
            return;
        }
        self.slots[index].finish_resync(checkpoint, &mut self.budget, &mut out.deliver);
        self.issue_slot(index, now_ms, out);
    }

    pub fn on_resync_failed(
        &mut self,
        catch_gen: CancelGen,
        stream: StreamKey,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        self.fail_flight(catch_gen, stream, now_ms, out, true);
    }

    pub(crate) fn expire_sync(&mut self, now_ms: u64) {
        for slot in &mut self.slots {
            if let Sync::Flight {
                deadline_ms, kind, ..
            } = slot.sync
                && deadline_ms <= now_ms
            {
                slot.sync_backoff_ms = step_backoff(
                    slot.sync_backoff_ms,
                    self.config.backoff_base_ms,
                    self.config.backoff_max_ms,
                );
                slot.sync = Sync::Wait {
                    due_ms: now_ms.saturating_add(u64::from(slot.sync_backoff_ms)),
                    kind,
                };
            }
        }
    }

    pub(crate) fn issue_gaps(&mut self, now_ms: u64, out: &mut StreamOut) {
        for index in 0..self.slots.len() {
            self.issue_slot(index, now_ms, out);
        }
    }

    pub(crate) fn issue_slot(&mut self, index: usize, now_ms: u64, out: &mut StreamOut) {
        if self.blocked() || !matches!(self.phase, Phase::Open { .. }) {
            return;
        }
        match self.slots[index].sync {
            Sync::Flight { .. } => return,
            Sync::Wait { due_ms, .. } if due_ms > now_ms => return,
            Sync::Wait { kind, .. } => {
                self.start_flight(index, now_ms, out, kind);
                return;
            }
            Sync::Idle => {}
        }
        if self.slots[index].in_resync() {
            return;
        }
        if self.slots[index].need_open
            && let Some(from_seq) = self.slots[index].open_from()
        {
            self.start_catch_up(index, now_ms, out, from_seq, None, true);
            return;
        }
        if let Some((from_seq, to_seq)) = self.slots[index].gap_range() {
            self.start_catch_up(index, now_ms, out, from_seq, Some(to_seq), false);
        }
    }

    fn start_flight(&mut self, index: usize, now_ms: u64, out: &mut StreamOut, kind: FlightKind) {
        match kind {
            FlightKind::Resync => self.start_resync(index, now_ms, out),
            FlightKind::CatchUp { open: true } => {
                if let Some(from_seq) = self.slots[index].open_from() {
                    self.start_catch_up(index, now_ms, out, from_seq, None, true);
                } else {
                    self.slots[index].sync = Sync::Idle;
                }
            }
            FlightKind::CatchUp { open: false } => {
                if let Some((from_seq, to_seq)) = self.slots[index].gap_range() {
                    self.start_catch_up(index, now_ms, out, from_seq, Some(to_seq), false);
                } else {
                    self.slots[index].sync = Sync::Idle;
                    self.issue_slot(index, now_ms, out);
                }
            }
        }
    }

    fn start_catch_up(
        &mut self,
        index: usize,
        now_ms: u64,
        out: &mut StreamOut,
        from_seq: u64,
        to_seq: Option<u64>,
        open: bool,
    ) {
        let catch_gen = self.catch.next();
        self.slots[index].sync = Sync::Flight {
            catch_gen,
            deadline_ms: now_ms.saturating_add(u64::from(self.config.sync_timeout_ms)),
            kind: FlightKind::CatchUp { open },
        };
        out.sync.push(StreamSync::CatchUp {
            stream: self.slots[index].key,
            from_seq,
            to_seq,
            catch_gen,
        });
    }

    fn start_resync(&mut self, index: usize, now_ms: u64, out: &mut StreamOut) {
        let catch_gen = self.catch.next();
        self.slots[index].sync = Sync::Flight {
            catch_gen,
            deadline_ms: now_ms.saturating_add(u64::from(self.config.sync_timeout_ms)),
            kind: FlightKind::Resync,
        };
        out.sync.push(StreamSync::Resync {
            stream: self.slots[index].key,
            catch_gen,
        });
    }

    fn on_overflow(&mut self, index: usize, frame: StreamFrame, now_ms: u64, out: &mut StreamOut) {
        if crate::stream_gap::Slot::frame_over_cap(frame.bytes.len()) {
            self.evict_for_resync(index, now_ms, out);
            return;
        }
        let victim = self.largest_holder().unwrap_or(index);
        if victim != index {
            self.evict_for_resync(victim, now_ms, out);
            match self.slots[index].hold(frame, &mut self.budget) {
                Ingest::Held => return,
                Ingest::Overflow(_) => {}
            }
        }
        self.evict_for_resync(index, now_ms, out);
    }

    fn largest_holder(&self) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.pending.is_empty())
            .max_by_key(|(_, slot)| (slot.held_frames(), slot.pending_bytes))
            .map(|(index, _)| index)
    }

    fn evict_for_resync(&mut self, index: usize, now_ms: u64, out: &mut StreamOut) {
        self.slots[index].dropped = true;
        self.slots[index].clear_pending(&mut self.budget);
        if self.slots[index].in_resync() {
            return;
        }
        self.start_resync(index, now_ms, out);
    }

    fn fail_flight(
        &mut self,
        catch_gen: CancelGen,
        stream: StreamKey,
        now_ms: u64,
        out: &mut StreamOut,
        resync: bool,
    ) {
        let Some(index) = self.slot_index(stream) else {
            return;
        };
        let Sync::Flight {
            catch_gen: live,
            kind,
            ..
        } = self.slots[index].sync
        else {
            return;
        };
        if !catch_gen.is_current(live) {
            return;
        }
        if resync != matches!(kind, FlightKind::Resync) {
            return;
        }
        self.park_sync(index, now_ms, kind);
        self.issue_slot(index, now_ms, out);
    }
}
