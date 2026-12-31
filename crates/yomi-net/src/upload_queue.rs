use alloc::collections::VecDeque;
use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_id::EntityKey;
use yomi_storage::{StorageError, StorageTx, StoreRead, UPLOAD_JOB_CAP, UploadInsert};

use crate::machine::NetMachine;
use crate::retry::retry_delay_ms;
use crate::types::{FinishKind, HostOutcome, NetFinish, NetOut, UploadAck};
use crate::upload::{
    NO_PROGRESS_LIMIT, UPLOAD_REQ_BASE, UploadConfig, UploadEnd, UploadError, UploadFinish,
    UploadSpec,
};
use crate::upload_http::{chunk_call, create_call, query_call};
use crate::upload_net::{live_from_row, target_ready};
use crate::upload_url::{resolve_location, upload_target};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Create,
    Query,
    Chunk,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ack {
    Create,
    Progress,
    Conflict,
}

pub(crate) struct Live {
    pub(crate) upload_id: u64,
    pub(crate) parent: EntityKey,
    pub(crate) step: Step,
    pub(crate) cancel: bool,
    pub(crate) req_id: Option<u64>,
    pub(crate) ack: Option<UploadAck>,
    pub(crate) stall: u8,
    pub(crate) due_ms: u64,
    pub(crate) url: CompactString,
}

/// Resumable chunked upload queue. Chunks carry `BlobSlice` only.
///
/// Terminal finishes wait in a buffer of [`UPLOAD_JOB_CAP`]. If the caller has
/// not drained it, the oldest finish is dropped and the newest is kept.
pub struct UploadQueue {
    config: UploadConfig,
    live: Vec<Live>,
    done: VecDeque<UploadFinish>,
    next_req: u64,
}

impl UploadQueue {
    pub fn new(config: UploadConfig) -> Self {
        Self {
            config: config.clamped(),
            live: Vec::new(),
            done: VecDeque::with_capacity(UPLOAD_JOB_CAP),
            next_req: UPLOAD_REQ_BASE,
        }
    }

    pub fn restore(&mut self, read: &dyn StoreRead) -> Result<(), StorageError> {
        self.live.clear();
        for row in read.active_uploads()? {
            self.live.push(live_from_row(&row));
        }
        Ok(())
    }

    pub fn enqueue(
        &mut self,
        tx: &mut dyn StorageTx,
        spec: &UploadSpec,
        now_ms: u64,
    ) -> Result<u64, UploadError> {
        if self.live.len() >= usize::from(self.config.job_cap) {
            return Err(UploadError::Full);
        }
        if spec.total_bytes == 0 {
            return Err(UploadError::Empty);
        }
        if yomi_storage::url_ok(spec.create_url.as_str()).is_err() {
            return Err(UploadError::Url);
        }
        let chunk = if spec.chunk_bytes == 0 {
            self.config.chunk_bytes
        } else {
            spec.chunk_bytes.min(self.config.chunk_bytes)
        };
        let upload_id = tx
            .insert_upload(&UploadInsert {
                parent_kind: spec.parent.kind.0,
                parent_local: spec.parent.local_raw,
                blob: spec.blob,
                total_bytes: spec.total_bytes,
                chunk_bytes: chunk,
                create_url: spec.create_url.as_str(),
                now_ms,
            })
            .map_err(|_| UploadError::Storage)?;
        self.live.push(Live {
            upload_id,
            parent: spec.parent,
            step: Step::Create,
            cancel: false,
            req_id: None,
            ack: None,
            stall: 0,
            due_ms: now_ms,
            url: spec.create_url.clone(),
        });
        Ok(upload_id)
    }

    pub fn drive(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        self.settle(tx, machine, now_ms, out)?;
        self.reconcile(tx, machine, now_ms)?;
        let mut index = 0;
        while index < self.live.len() {
            if self.live[index].req_id.is_some()
                || self.live[index].cancel
                || self.live[index].due_ms > now_ms
                || !target_ready(self.live[index].url.as_str(), machine)
            {
                index += 1;
                continue;
            }
            if self.submit_one(tx, machine, index, now_ms, out)? {
                index += 1;
            }
        }
        self.settle(tx, machine, now_ms, out)
    }

    pub fn on_outcome(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        outcome: HostOutcome,
        now_ms: u64,
        jitter_u64: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        self.reconcile(tx, machine, now_ms)?;
        self.note_ack(machine, &outcome);
        machine.on_outcome(outcome, now_ms, jitter_u64, out);
        self.settle(tx, machine, now_ms, out)
    }

    pub fn tick(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        now_ms: u64,
        jitter_u64: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        machine.tick(now_ms, jitter_u64, out);
        self.settle(tx, machine, now_ms, out)?;
        self.drive(tx, machine, now_ms, out)
    }

    pub fn cancel(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        upload_id: u64,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        self.reconcile(tx, machine, now_ms)?;
        let Some(index) = self
            .live
            .iter()
            .position(|live| live.upload_id == upload_id)
        else {
            return Ok(());
        };
        self.live[index].cancel = true;
        match self.live[index].req_id {
            Some(req_id) if machine.tracks(req_id) => {
                machine.cancel(req_id, out);
                self.settle(tx, machine, now_ms, out)
            }
            _ => self.terminal(tx, index, UploadEnd::Cancelled),
        }
    }

    pub fn take_finish(&mut self) -> Option<UploadFinish> {
        self.done.pop_front()
    }

    /// Actionable upload deadline. A gated machine waits for the next release.
    pub fn next_due_ms(&self, machine: &NetMachine, now_ms: u64) -> Option<u64> {
        self.live
            .iter()
            .filter_map(|live| {
                if live.cancel {
                    return live
                        .req_id
                        .is_none_or(|req_id| !machine.tracks(req_id))
                        .then_some(now_ms);
                }
                (live.req_id.is_none_or(|req_id| !machine.tracks(req_id))
                    && target_ready(live.url.as_str(), machine))
                .then_some(live.due_ms)
            })
            .min()
    }

    fn reconcile(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &NetMachine,
        now_ms: u64,
    ) -> Result<(), UploadError> {
        let mut index = 0;
        while index < self.live.len() {
            let Some(req_id) = self.live[index].req_id else {
                index += 1;
                continue;
            };
            if machine.tracks(req_id) {
                index += 1;
                continue;
            }
            self.live[index].req_id = None;
            self.live[index].ack = None;
            if self.live[index].cancel {
                self.terminal(tx, index, UploadEnd::Cancelled)?;
                continue;
            }
            self.live[index].due_ms = now_ms;
            index += 1;
        }
        Ok(())
    }

    fn note_ack(&mut self, machine: &NetMachine, outcome: &HostOutcome) {
        if !machine.accepts_outcome(outcome.req_id, outcome.cancel_gen) {
            return;
        }
        let Some(live) = self
            .live
            .iter_mut()
            .find(|live| live.req_id == Some(outcome.req_id))
        else {
            return;
        };
        live.ack = outcome.upload.clone();
    }

    pub(crate) fn settle(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &NetMachine,
        now_ms: u64,
        out: &NetOut,
    ) -> Result<(), UploadError> {
        for finish in &out.finish {
            self.on_finish(tx, machine, now_ms, finish)?;
        }
        Ok(())
    }

    fn submit_one(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        index: usize,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<bool, UploadError> {
        let Some(row) = tx
            .upload_row(self.live[index].upload_id)
            .map_err(|_| UploadError::Storage)?
        else {
            self.terminal(tx, index, UploadEnd::Failed)?;
            return Ok(false);
        };
        if row.acked_offset >= row.total_bytes {
            self.terminal(tx, index, UploadEnd::Complete)?;
            return Ok(false);
        }
        let req_id = self.fresh_req();
        let target = match (self.live[index].step, row.upload_url.as_deref()) {
            (Step::Create, _) | (_, None) => upload_target(&row.create_url, machine.api_base()),
            (_, Some(url)) => upload_target(url, machine.api_base()),
        };
        let Ok(target) = target else {
            self.terminal(tx, index, UploadEnd::Failed)?;
            return Ok(false);
        };
        let call = match (self.live[index].step, row.upload_url.as_deref()) {
            (Step::Create, _) | (_, None) => create_call(&row, req_id, target),
            (Step::Query, Some(_)) => query_call(req_id, target),
            (Step::Chunk, Some(_)) => chunk_call(&row, req_id, target),
        };
        match machine.submit_upload(call, now_ms, out) {
            Ok(()) => {
                self.live[index].req_id = Some(req_id);
                Ok(true)
            }
            Err(crate::NetError::Full) => {
                let delay = retry_delay_ms(machine.config, 0, 0);
                self.live[index].due_ms = now_ms.saturating_add(u64::from(delay));
                Ok(true)
            }
            Err(_) => {
                self.terminal(tx, index, UploadEnd::Failed)?;
                Ok(false)
            }
        }
    }

    fn on_finish(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &NetMachine,
        now_ms: u64,
        finish: &NetFinish,
    ) -> Result<(), UploadError> {
        let Some(index) = self
            .live
            .iter()
            .position(|live| live.req_id == Some(finish.req_id))
        else {
            return Ok(());
        };
        self.live[index].req_id = None;
        if self.live[index].cancel {
            return self.terminal(tx, index, UploadEnd::Cancelled);
        }
        match finish.kind {
            FinishKind::Offline | FinishKind::Cancelled => Ok(()),
            FinishKind::Ok => self.on_ok(tx, machine, now_ms, index),
            FinishKind::Http if finish.status == 409 => {
                self.on_conflict(tx, machine, now_ms, index)
            }
            FinishKind::Http | FinishKind::Transport | FinishKind::Timeout | FinishKind::Auth => {
                self.terminal(tx, index, UploadEnd::Failed)
            }
        }
    }

    fn on_ok(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &NetMachine,
        now_ms: u64,
        index: usize,
    ) -> Result<(), UploadError> {
        let step = self.live[index].step;
        let ack = self.live[index].ack.clone();
        if step == Step::Create {
            let Some(location) = ack.as_ref().and_then(|ack| ack.url.as_deref()) else {
                return self.stall(tx, machine, now_ms, index);
            };
            let Ok(url) = resolve_location(location, machine.api_base()) else {
                return self.terminal(tx, index, UploadEnd::Failed);
            };
            let offset = ack.as_ref().and_then(|ack| ack.offset).unwrap_or(0);
            let upload_id = self.live[index].upload_id;
            let Some(row) = tx.upload_row(upload_id).map_err(|_| UploadError::Storage)? else {
                return self.terminal(tx, index, UploadEnd::Failed);
            };
            if offset > row.total_bytes {
                return self.terminal(tx, index, UploadEnd::Failed);
            }
            tx.ack_upload(upload_id, offset.min(row.total_bytes), Some(url.as_str()))
                .map_err(|_| UploadError::Storage)?;
            self.live[index].url = url;
            return self.apply_offset(tx, machine, now_ms, index, offset, Ack::Create);
        }
        let Some(acked) = ack.as_ref().and_then(|ack| ack.offset) else {
            return self.stall(tx, machine, now_ms, index);
        };
        self.apply_offset(tx, machine, now_ms, index, acked, Ack::Progress)
    }

    fn on_conflict(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &NetMachine,
        now_ms: u64,
        index: usize,
    ) -> Result<(), UploadError> {
        let Some(acked) = self.live[index].ack.as_ref().and_then(|ack| ack.offset) else {
            return self.stall(tx, machine, now_ms, index);
        };
        self.apply_offset(tx, machine, now_ms, index, acked, Ack::Conflict)
    }

    fn apply_offset(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &NetMachine,
        now_ms: u64,
        index: usize,
        acked: u64,
        kind: Ack,
    ) -> Result<(), UploadError> {
        let upload_id = self.live[index].upload_id;
        let Some(row) = tx.upload_row(upload_id).map_err(|_| UploadError::Storage)? else {
            return self.terminal(tx, index, UploadEnd::Failed);
        };
        if acked > row.total_bytes {
            return self.terminal(tx, index, UploadEnd::Failed);
        }
        let created = kind == Ack::Create;
        if !created
            && acked == row.acked_offset
            && (kind == Ack::Conflict
                || self.live[index].step == Step::Chunk
                || self.live[index].stall > 0)
        {
            return self.stall(tx, machine, now_ms, index);
        }
        tx.ack_upload(upload_id, acked, None)
            .map_err(|_| UploadError::Storage)?;
        if acked > row.acked_offset || created {
            self.progress(index, now_ms);
        } else {
            self.live[index].ack = None;
            self.live[index].due_ms = now_ms;
        }
        if acked >= row.total_bytes {
            return self.terminal(tx, index, UploadEnd::Complete);
        }
        self.live[index].step = if created { Step::Query } else { Step::Chunk };
        Ok(())
    }

    fn stall(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &NetMachine,
        now_ms: u64,
        index: usize,
    ) -> Result<(), UploadError> {
        self.live[index].stall = self.live[index].stall.saturating_add(1);
        self.live[index].ack = None;
        if self.live[index].stall >= NO_PROGRESS_LIMIT {
            return self.terminal(tx, index, UploadEnd::Failed);
        }
        let delay = retry_delay_ms(machine.config, self.live[index].stall, 0);
        self.live[index].due_ms = now_ms.saturating_add(u64::from(delay));
        self.live[index].step = Step::Query;
        Ok(())
    }

    fn progress(&mut self, index: usize, now_ms: u64) {
        self.live[index].stall = 0;
        self.live[index].due_ms = now_ms;
        self.live[index].ack = None;
    }

    fn terminal(
        &mut self,
        tx: &mut dyn StorageTx,
        index: usize,
        kind: UploadEnd,
    ) -> Result<(), UploadError> {
        let live = self.live.remove(index);
        tx.delete_upload(live.upload_id)
            .map_err(|_| UploadError::Storage)?;
        if self.done.len() >= UPLOAD_JOB_CAP {
            self.done.pop_front();
        }
        self.done.push_back(UploadFinish {
            upload_id: live.upload_id,
            parent: live.parent,
            kind,
        });
        Ok(())
    }

    fn fresh_req(&mut self) -> u64 {
        self.next_req = self.next_req.saturating_add(1);
        self.next_req
    }
}

impl Default for UploadQueue {
    fn default() -> Self {
        Self::new(UploadConfig::DEFAULT)
    }
}
