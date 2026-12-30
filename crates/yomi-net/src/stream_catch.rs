use alloc::vec::Vec;

use yomi_prim::CancelGen;

use crate::stream::{StreamFrame, StreamKey, StreamOut, StreamSync};
use crate::stream_gap::{Catch, Ingest, step_backoff};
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
        self.note_rx(now_ms);
        self.take_frame(stream, seq, bytes, now_ms, out);
    }

    pub fn on_catch_up(
        &mut self,
        catch_gen: CancelGen,
        stream: StreamKey,
        frames: Vec<StreamFrame>,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        let Some(index) = self.slots.iter().position(|slot| slot.key == stream) else {
            return;
        };
        if !matches!(
            self.slots[index].catch,
            Catch::Flight { catch_gen: live, .. } if catch_gen.is_current(live)
        ) {
            return;
        }
        self.slots[index].catch = Catch::Idle;
        if frames.is_empty() {
            self.fail_catch(index, now_ms);
            return;
        }
        let before = self.slots[index].delivered;
        for frame in frames {
            if frame.stream != stream {
                continue;
            }
            self.ingest_at(index, frame, out);
            if self.slots[index].resync.is_some() {
                return;
            }
        }
        if self.slots[index].delivered == before && self.slots[index].gap_range().is_some() {
            self.fail_catch(index, now_ms);
            return;
        }
        self.slots[index].catch_backoff_ms = 0;
        self.issue_slot_gap(index, now_ms, out);
    }

    pub fn on_catch_up_failed(
        &mut self,
        catch_gen: CancelGen,
        stream: StreamKey,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        let Some(index) = self.slots.iter().position(|slot| slot.key == stream) else {
            return;
        };
        if !matches!(
            self.slots[index].catch,
            Catch::Flight { catch_gen: live, .. } if catch_gen.is_current(live)
        ) {
            return;
        }
        self.fail_catch(index, now_ms);
        self.drive(now_ms, out);
    }

    pub fn on_resync(
        &mut self,
        catch_gen: CancelGen,
        stream: StreamKey,
        checkpoint: u64,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        let Some(slot) = self.slots.iter_mut().find(|slot| slot.key == stream) else {
            return;
        };
        if !slot.resync.is_some_and(|live| catch_gen.is_current(live)) {
            return;
        }
        slot.finish_resync(checkpoint);
        self.drive(now_ms, out);
    }

    pub(crate) fn expire_catch(&mut self, now_ms: u64) {
        for slot in &mut self.slots {
            if let Catch::Flight { deadline_ms, .. } = slot.catch
                && deadline_ms <= now_ms
            {
                slot.catch_backoff_ms = step_backoff(
                    slot.catch_backoff_ms,
                    self.config.catch_backoff_base_ms,
                    self.config.catch_backoff_max_ms,
                );
                slot.catch = Catch::Wait {
                    due_ms: now_ms.saturating_add(u64::from(slot.catch_backoff_ms)),
                };
            }
        }
    }

    pub(crate) fn issue_gaps(&mut self, now_ms: u64, out: &mut StreamOut) {
        for index in 0..self.slots.len() {
            self.issue_slot_gap(index, now_ms, out);
        }
    }

    fn take_frame(
        &mut self,
        stream: StreamKey,
        seq: u64,
        bytes: Vec<u8>,
        now_ms: u64,
        out: &mut StreamOut,
    ) {
        if self.slot_mut(stream).is_err() {
            return;
        }
        let Some(index) = self.slots.iter().position(|slot| slot.key == stream) else {
            return;
        };
        self.ingest_at(index, StreamFrame { stream, seq, bytes }, out);
        self.issue_slot_gap(index, now_ms, out);
    }

    fn ingest_at(&mut self, index: usize, frame: StreamFrame, out: &mut StreamOut) {
        match self.slots[index].ingest(frame, self.config, &mut out.deliver) {
            Ingest::Held => {}
            Ingest::Overflow => self.begin_resync(index, out),
        }
    }

    fn begin_resync(&mut self, index: usize, out: &mut StreamOut) {
        self.slots[index].clear_pending();
        self.slots[index].catch = Catch::Idle;
        let catch_gen = self.catch.next();
        self.slots[index].resync = Some(catch_gen);
        out.sync.push(StreamSync::Resync {
            stream: self.slots[index].key,
            catch_gen,
        });
    }

    fn fail_catch(&mut self, index: usize, now_ms: u64) {
        if self.slots[index].gap_range().is_none() {
            self.slots[index].catch = Catch::Idle;
            return;
        }
        self.slots[index].catch_backoff_ms = step_backoff(
            self.slots[index].catch_backoff_ms,
            self.config.catch_backoff_base_ms,
            self.config.catch_backoff_max_ms,
        );
        self.slots[index].catch = Catch::Wait {
            due_ms: now_ms.saturating_add(u64::from(self.slots[index].catch_backoff_ms)),
        };
    }

    fn issue_slot_gap(&mut self, index: usize, now_ms: u64, out: &mut StreamOut) {
        if self.blocked() || !matches!(self.phase, Phase::Open { .. }) {
            return;
        }
        if self.slots[index].resync.is_some() {
            return;
        }
        let Some((from_seq, to_seq)) = self.slots[index].gap_range() else {
            self.slots[index].catch = Catch::Idle;
            return;
        };
        match self.slots[index].catch {
            Catch::Flight { .. } => {}
            Catch::Wait { due_ms } if due_ms > now_ms => {}
            Catch::Idle | Catch::Wait { .. } => {
                let catch_gen = self.catch.next();
                self.slots[index].catch = Catch::Flight {
                    catch_gen,
                    deadline_ms: now_ms.saturating_add(u64::from(self.config.catch_timeout_ms)),
                };
                out.sync.push(StreamSync::CatchUp {
                    stream: self.slots[index].key,
                    from_seq,
                    to_seq,
                    catch_gen,
                });
            }
        }
    }
}
