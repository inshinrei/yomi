use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::CancelGen;
use yomi_storage::{StorageError, StorageTx, StoreRead, UploadInsert, UploadRow};

use crate::machine::NetMachine;
use crate::types::{FinishKind, HostOutcome, NetFinish, NetOut};
use crate::upload::{
    UploadConfig, UploadEnd, UploadError, UploadFinish, UploadJob, UploadSpec, req_id_for,
    upload_id_of,
};
use crate::upload_http::{chunk_body_ok, chunk_call, create_call, query_call};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Create,
    Query,
    Chunk,
}

struct Live {
    upload_id: u64,
    step: Step,
    inflight: bool,
    cancel: bool,
    req_id: u64,
    cancel_gen: Option<CancelGen>,
    ack_offset: Option<u64>,
    ack_url: Option<CompactString>,
}

/// Resumable chunked upload queue. Chunks carry `BlobSlice` only.
pub struct UploadQueue {
    config: UploadConfig,
    live: Vec<Live>,
    done: Vec<UploadFinish>,
}

impl UploadQueue {
    pub fn new(config: UploadConfig) -> Self {
        Self {
            config: config.clamped(),
            live: Vec::new(),
            done: Vec::new(),
        }
    }

    pub fn view(row: &UploadRow) -> UploadJob {
        UploadJob {
            upload_id: row.upload_id,
            parent_barrier: EntityKey {
                kind: EntityKind(row.parent_kind),
                local_raw: row.parent_local,
            },
            blob: row.blob,
            total_bytes: row.total_bytes,
            chunk_bytes: row.chunk_bytes,
            uploaded_offset: row.acked_offset,
            upload_url: row.upload_url.as_deref().map(CompactString::from),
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
        if spec.create_url.is_empty() {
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
            step: Step::Create,
            inflight: false,
            cancel: false,
            req_id: req_id_for(upload_id),
            cancel_gen: None,
            ack_offset: None,
            ack_url: None,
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
        let mut index = 0;
        while index < self.live.len() {
            if self.live[index].inflight || self.live[index].cancel {
                index += 1;
                continue;
            }
            self.submit_one(tx, machine, index, now_ms, out)?;
            index += 1;
        }
        self.settle(tx, out)
    }

    pub fn note_outcome(&mut self, outcome: &HostOutcome) {
        let Some(id) = upload_id_of(outcome.req_id) else {
            return;
        };
        let Some(live) = self.live.iter_mut().find(|live| live.upload_id == id) else {
            return;
        };
        let Some(cancel_gen) = live.cancel_gen else {
            return;
        };
        if !outcome.cancel_gen.is_current(cancel_gen) {
            return;
        }
        live.ack_offset = outcome.upload_offset;
        live.ack_url = outcome.upload_url.clone();
    }

    pub fn settle(&mut self, tx: &mut dyn StorageTx, out: &NetOut) -> Result<(), UploadError> {
        for send in &out.send {
            let Some(id) = upload_id_of(send.req_id) else {
                continue;
            };
            if let Some(live) = self.live.iter_mut().find(|live| live.upload_id == id) {
                live.cancel_gen = Some(send.cancel_gen);
                live.inflight = true;
            }
        }
        for finish in &out.finish {
            self.on_finish(tx, finish)?;
        }
        Ok(())
    }

    pub fn cancel(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        upload_id: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        let Some(index) = self
            .live
            .iter()
            .position(|live| live.upload_id == upload_id)
        else {
            return Err(UploadError::Unknown);
        };
        self.live[index].cancel = true;
        if self.live[index].inflight {
            machine.cancel(self.live[index].req_id, out);
            return self.settle(tx, out);
        }
        self.terminal(tx, index, UploadEnd::Cancelled)
    }

    pub fn take_finish(&mut self) -> Option<UploadFinish> {
        if self.done.is_empty() {
            None
        } else {
            Some(self.done.remove(0))
        }
    }

    /// Actionable upload deadline. Inflight HTTP deadlines stay on [`NetMachine`].
    pub fn next_due_ms(&self, now_ms: u64) -> Option<u64> {
        self.live
            .iter()
            .any(|live| !live.inflight && !live.cancel)
            .then_some(now_ms)
    }

    fn submit_one(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        index: usize,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        let Some(row) = tx
            .upload_row(self.live[index].upload_id)
            .map_err(|_| UploadError::Storage)?
        else {
            return self.terminal(tx, index, UploadEnd::Failed);
        };
        if row.acked_offset >= row.total_bytes {
            return self.terminal(tx, index, UploadEnd::Complete);
        }
        let call = match (self.live[index].step, row.upload_url.as_deref()) {
            (Step::Create, _) | (_, None) => create_call(&row),
            (Step::Query, Some(url)) => query_call(&row, url),
            (Step::Chunk, Some(url)) => {
                let call = chunk_call(&row, url);
                if !chunk_body_ok(&call.body) {
                    return self.terminal(tx, index, UploadEnd::Failed);
                }
                call
            }
        };
        match machine.submit(call, now_ms, out) {
            Ok(()) => Ok(()),
            Err(crate::NetError::Duplicate) => Ok(()),
            Err(_) => Err(UploadError::Full),
        }
    }

    fn on_finish(&mut self, tx: &mut dyn StorageTx, finish: &NetFinish) -> Result<(), UploadError> {
        let Some(id) = upload_id_of(finish.req_id) else {
            return Ok(());
        };
        let Some(index) = self.live.iter().position(|live| live.upload_id == id) else {
            return Ok(());
        };
        self.live[index].inflight = false;
        self.live[index].cancel_gen = None;
        if self.live[index].cancel {
            return self.terminal(tx, index, UploadEnd::Cancelled);
        }
        match finish.kind {
            FinishKind::Offline | FinishKind::Cancelled => Ok(()),
            FinishKind::Ok => self.on_ok(tx, index),
            FinishKind::Http if finish.status == 409 => self.on_conflict(tx, index),
            FinishKind::Http | FinishKind::Transport | FinishKind::Timeout | FinishKind::Auth => {
                self.terminal(tx, index, UploadEnd::Failed)
            }
        }
    }

    fn on_ok(&mut self, tx: &mut dyn StorageTx, index: usize) -> Result<(), UploadError> {
        let step = self.live[index].step;
        let offset = self.live[index].ack_offset;
        let url = self.live[index].ack_url.clone();
        let upload_id = self.live[index].upload_id;
        match step {
            Step::Create => {
                let Some(url) = url.as_deref() else {
                    return self.terminal(tx, index, UploadEnd::Failed);
                };
                tx.ack_upload(upload_id, offset.unwrap_or(0), Some(url))
                    .map_err(|_| UploadError::Storage)?;
                self.live[index].step = Step::Query;
                self.clear_ack(index);
                Ok(())
            }
            Step::Query | Step::Chunk => {
                let Some(acked) = offset else {
                    self.live[index].step = Step::Query;
                    self.clear_ack(index);
                    return Ok(());
                };
                let Some(row) = tx.upload_row(upload_id).map_err(|_| UploadError::Storage)? else {
                    return self.terminal(tx, index, UploadEnd::Failed);
                };
                if acked > row.total_bytes {
                    return self.terminal(tx, index, UploadEnd::Failed);
                }
                tx.ack_upload(upload_id, acked, url.as_deref())
                    .map_err(|_| UploadError::Storage)?;
                self.clear_ack(index);
                if acked >= row.total_bytes {
                    return self.terminal(tx, index, UploadEnd::Complete);
                }
                self.live[index].step = Step::Chunk;
                Ok(())
            }
        }
    }

    fn on_conflict(&mut self, tx: &mut dyn StorageTx, index: usize) -> Result<(), UploadError> {
        if let Some(acked) = self.live[index].ack_offset {
            let upload_id = self.live[index].upload_id;
            tx.ack_upload(upload_id, acked, self.live[index].ack_url.as_deref())
                .map_err(|_| UploadError::Storage)?;
            self.live[index].step = Step::Chunk;
            self.clear_ack(index);
            return Ok(());
        }
        self.live[index].step = Step::Query;
        Ok(())
    }

    fn terminal(
        &mut self,
        tx: &mut dyn StorageTx,
        index: usize,
        kind: UploadEnd,
    ) -> Result<(), UploadError> {
        let live = self.live.remove(index);
        let row = tx
            .delete_upload(live.upload_id)
            .map_err(|_| UploadError::Storage)?;
        let parent = match row {
            Some(row) => EntityKey {
                kind: EntityKind(row.parent_kind),
                local_raw: row.parent_local,
            },
            None => {
                return Err(UploadError::Unknown);
            }
        };
        self.done.push(UploadFinish {
            upload_id: live.upload_id,
            parent,
            kind,
        });
        Ok(())
    }

    fn clear_ack(&mut self, index: usize) {
        self.live[index].ack_offset = None;
        self.live[index].ack_url = None;
    }
}

impl Default for UploadQueue {
    fn default() -> Self {
        Self::new(UploadConfig::DEFAULT)
    }
}

fn live_from_row(row: &UploadRow) -> Live {
    Live {
        upload_id: row.upload_id,
        step: if row.upload_url.is_some() {
            Step::Query
        } else {
            Step::Create
        },
        inflight: false,
        cancel: false,
        req_id: req_id_for(row.upload_id),
        cancel_gen: None,
        ack_offset: None,
        ack_url: None,
    }
}
