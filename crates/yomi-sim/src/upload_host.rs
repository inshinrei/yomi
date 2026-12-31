#![cfg(test)]

use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_net::{
    HostOutcome, HostResult, HttpMethod, HttpRequestEffect, NetMachine, NetOut, RequestBody,
    UploadAck, UploadQueue, UploadSpec,
};
use yomi_outbox::OutboxWorker;
use yomi_storage::{BlobId, StoragePort};

use crate::outbox_mem::MemOutbox;

pub(crate) const CHAT_A: u64 = 11;
pub(crate) const CHAT_B: u64 = 22;
pub(crate) const MSG_A: u64 = 101;
pub(crate) const MSG_B: u64 = 102;
pub(crate) const MSG_A2: u64 = 103;

pub(crate) fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(1),
        local_raw: local,
    }
}

fn spec(local: u64, total: u64) -> UploadSpec {
    UploadSpec {
        parent: key(local),
        blob: BlobId([9; 16]),
        total_bytes: total,
        chunk_bytes: 8,
        create_url: "/v1/uploads".into(),
    }
}

pub(crate) fn enqueue_msg(store: &mut MemOutbox, msg: u64, chat: u64, now_ms: u64) -> u64 {
    let payload = LocalPayload::encode(1, key(msg), &[]).unwrap();
    store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx_for_parent(tx, key(msg), key(chat), 1, &payload, now_ms)
        })
        .unwrap()
}

pub(crate) struct Host {
    pub(crate) store: MemOutbox,
    pub(crate) queue: UploadQueue,
    pub(crate) machine: NetMachine,
    pub(crate) worker: OutboxWorker,
    pub(crate) out: NetOut,
    pub(crate) now_ms: u64,
}

impl Host {
    pub(crate) fn new() -> Self {
        let mut machine = NetMachine::default();
        let mut out = NetOut::new();
        machine.set_online(true, 0, &mut out);
        machine.set_api_base(Some("https://api.example".into()), 0, &mut out);
        machine.set_session_live(true, 0, &mut out);
        Self {
            store: MemOutbox::default(),
            queue: UploadQueue::default(),
            machine,
            worker: OutboxWorker::with_defaults(),
            out: NetOut::new(),
            now_ms: 1,
        }
    }

    pub(crate) fn start_upload(&mut self, local: u64, total: u64) -> u64 {
        self.store
            .write_tx(|tx| {
                self.queue
                    .enqueue(tx, &spec(local, total), 1)
                    .map_err(|_| yomi_storage::StorageError::Constraint)
            })
            .unwrap()
    }

    pub(crate) fn drive(&mut self) {
        self.out.clear();
        self.store
            .write_tx(|tx| {
                self.queue
                    .drive(tx, &mut self.machine, self.now_ms, &mut self.out)
                    .map_err(|_| yomi_storage::StorageError::Constraint)
            })
            .unwrap();
    }

    pub(crate) fn reply(&mut self, status: u16, offset: Option<u64>, url: Option<&str>) {
        let send = self.out.send.last().expect("send").clone();
        self.deliver(&send, status, offset, url);
    }

    pub(crate) fn deliver(
        &mut self,
        send: &HttpRequestEffect,
        status: u16,
        offset: Option<u64>,
        url: Option<&str>,
    ) {
        let outcome = HostOutcome {
            req_id: send.req_id,
            cancel_gen: send.cancel_gen,
            retry_after_ms: None,
            auth: yomi_net::AuthClass::NotAuth,
            result: HostResult::Http {
                status,
                body: Vec::new(),
                etag: None,
            },
            upload: Some(UploadAck {
                offset,
                url: url.map(Into::into),
            }),
        };
        self.out.clear();
        self.store
            .write_tx(|tx| {
                self.queue
                    .on_outcome(
                        tx,
                        &mut self.machine,
                        outcome,
                        self.now_ms,
                        0,
                        &mut self.out,
                    )
                    .map_err(|_| yomi_storage::StorageError::Constraint)
            })
            .unwrap();
    }

    pub(crate) fn claim(&mut self) -> Option<u64> {
        self.store
            .write_tx(|tx| {
                Ok(self
                    .worker
                    .claim_next(tx, 10, true)?
                    .map(|(meta, _, _)| meta.target().local_raw))
            })
            .unwrap()
    }

    pub(crate) fn finish_upload(&mut self) {
        self.drive();
        self.reply(201, Some(0), Some("/v1/uploads/1"));
        self.drive();
        self.reply(200, Some(0), None);
        loop {
            self.drive();
            if self.out.send.is_empty() {
                break;
            }
            match self.out.send[0].method {
                HttpMethod::Head => self.reply(200, Some(self.acked()), None),
                HttpMethod::Patch => {
                    let next = match self.out.send[0].body {
                        RequestBody::BlobSlice { offset, len, .. } => offset + u64::from(len),
                        RequestBody::Bytes(_) => panic!("chunk used Bytes"),
                    };
                    self.reply(204, Some(next), None);
                }
                _ => panic!("unexpected upload method"),
            }
            if self.queue.take_finish().is_some() {
                break;
            }
        }
    }

    pub(crate) fn acked(&self) -> u64 {
        self.store
            .read_tx(|rx| rx.upload_row(1))
            .unwrap()
            .map(|row| row.acked_offset)
            .unwrap_or(0)
    }

    pub(crate) fn stall_until_fail(&mut self) {
        for _ in 0..12 {
            self.drive();
            if self.out.send.is_empty() {
                self.now_ms = self
                    .queue
                    .next_due_ms(&self.machine, self.now_ms)
                    .unwrap_or(self.now_ms);
                continue;
            }
            self.reply(200, None, None);
        }
    }
}
