#![cfg(test)]

use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_net::{
    FinishKind, HostOutcome, HostResult, HttpMethod, HttpRequestEffect, NetMachine, NetOut,
    RequestBody, UploadEnd, UploadQueue, UploadSpec,
};
use yomi_outbox::OutboxWorker;
use yomi_storage::{BlobId, StoragePort};

use crate::outbox_mem::MemOutbox;

const CHAT_A: u64 = 11;
const CHAT_B: u64 = 22;

fn key(local: u64) -> EntityKey {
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

fn enqueue_msg(store: &mut MemOutbox, local: u64, now_ms: u64) -> u64 {
    let payload = LocalPayload::encode(1, key(local), &[]).unwrap();
    store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(local), 1, &payload, now_ms))
        .unwrap()
}

struct Host {
    store: MemOutbox,
    queue: UploadQueue,
    machine: NetMachine,
    worker: OutboxWorker,
    out: NetOut,
}

impl Host {
    fn new() -> Self {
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
        }
    }

    fn start_upload(&mut self, local: u64, total: u64) -> u64 {
        self.store
            .write_tx(|tx| {
                self.queue
                    .enqueue(tx, &spec(local, total), 1)
                    .map_err(|_| yomi_storage::StorageError::Constraint)
            })
            .unwrap()
    }

    fn drive(&mut self) {
        self.out.clear();
        self.store
            .write_tx(|tx| {
                self.queue
                    .drive(tx, &mut self.machine, 1, &mut self.out)
                    .map_err(|_| yomi_storage::StorageError::Constraint)
            })
            .unwrap();
    }

    fn reply(&mut self, status: u16, offset: Option<u64>, url: Option<&str>) {
        let send = self.out.send.last().expect("send").clone();
        self.deliver(&send, status, offset, url);
    }

    fn deliver(
        &mut self,
        send: &HttpRequestEffect,
        status: u16,
        offset: Option<u64>,
        url: Option<&str>,
    ) {
        let mut outcome = HostOutcome::plain(
            send.req_id,
            send.cancel_gen,
            HostResult::Http {
                status,
                body: Vec::new(),
                etag: None,
            },
        );
        outcome.upload_offset = offset;
        outcome.upload_url = url.map(Into::into);
        self.queue.note_outcome(&outcome);
        self.out.clear();
        self.machine.on_outcome(outcome, 1, 0, &mut self.out);
        self.store
            .write_tx(|tx| {
                self.queue
                    .settle(tx, &self.out)
                    .map_err(|_| yomi_storage::StorageError::Constraint)
            })
            .unwrap();
    }

    fn claim(&mut self) -> Option<u64> {
        self.store
            .write_tx(|tx| {
                Ok(self
                    .worker
                    .claim_next(tx, 10, true)?
                    .map(|(meta, _, _)| meta.target().local_raw))
            })
            .unwrap()
    }

    fn finish_upload(&mut self) {
        self.drive();
        self.reply(201, Some(0), Some("https://api.example/v1/uploads/1"));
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

    fn acked(&self) -> u64 {
        self.store
            .read_tx(|rx| rx.upload_row(1))
            .unwrap()
            .map(|row| row.acked_offset)
            .unwrap_or(0)
    }
}

#[test]
fn same_chat_sends_park_while_other_chats_send() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, CHAT_A, 2);
    enqueue_msg(&mut host.store, CHAT_B, 3);
    enqueue_msg(&mut host.store, CHAT_A, 4);
    assert_eq!(host.claim(), Some(CHAT_B));
    assert_eq!(host.claim(), None);
    host.finish_upload();
    assert_eq!(host.claim(), Some(CHAT_A));
    assert_eq!(host.claim(), Some(CHAT_A));
}

#[test]
fn crash_mid_upload_resumes_from_last_acked_offset() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    host.reply(200, Some(0), None);
    host.drive();
    host.reply(204, Some(8), None);
    let row = host.store.read_tx(|rx| rx.upload_row(1)).unwrap().unwrap();
    let job = UploadQueue::view(&row);
    assert_eq!(job.uploaded_offset, 8);
    assert_eq!(job.parent_barrier, key(CHAT_A));
    host.queue = UploadQueue::default();
    host.machine = NetMachine::default();
    let mut out = NetOut::new();
    host.machine.set_online(true, 0, &mut out);
    host.machine
        .set_api_base(Some("https://api.example".into()), 0, &mut out);
    host.machine.set_session_live(true, 0, &mut out);
    host.store.read_tx(|rx| host.queue.restore(rx)).unwrap();
    host.drive();
    assert_eq!(host.out.send[0].method, HttpMethod::Head);
    host.reply(200, Some(8), None);
    host.drive();
    assert!(matches!(
        host.out.send[0].body,
        RequestBody::BlobSlice {
            offset: 8,
            len: 8,
            ..
        }
    ));
    host.reply(204, Some(16), None);
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Complete)
    );
}

#[test]
fn barrier_survives_restart_and_holds_same_chat() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, CHAT_A, 2);
    enqueue_msg(&mut host.store, CHAT_B, 3);
    host.queue = UploadQueue::default();
    host.store.read_tx(|rx| host.queue.restore(rx)).unwrap();
    assert!(
        host.store
            .read_tx(|rx| rx.send_barrier_held(1, CHAT_A))
            .unwrap()
    );
    assert_eq!(host.claim(), Some(CHAT_B));
    assert_eq!(host.claim(), None);
}

#[test]
fn short_server_offset_resumes_from_the_reported_offset() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    host.reply(200, Some(8), None);
    host.drive();
    host.reply(204, Some(4), None);
    let row = host.store.read_tx(|rx| rx.upload_row(1)).unwrap().unwrap();
    assert_eq!(row.acked_offset, 4);
}

#[test]
fn terminal_failure_releases_barrier_and_unparks_sends() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, CHAT_A, 2);
    host.drive();
    host.reply(404, None, None);
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Failed)
    );
    assert_eq!(host.claim(), Some(CHAT_A));
}

#[test]
fn cancel_releases_barrier() {
    let mut host = Host::new();
    let id = host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, CHAT_A, 2);
    host.drive();
    host.out.clear();
    host.store
        .write_tx(|tx| {
            host.queue
                .cancel(tx, &mut host.machine, id, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Cancelled)
    );
    assert_eq!(host.claim(), Some(CHAT_A));
}

#[test]
fn offline_keeps_barrier_and_does_not_finish() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, CHAT_A, 2);
    host.drive();
    host.out.clear();
    host.machine.set_online(false, 1, &mut host.out);
    host.store
        .write_tx(|tx| {
            host.queue
                .settle(tx, &host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert_eq!(host.out.finish[0].kind, FinishKind::Offline);
    assert!(host.queue.take_finish().is_none());
    assert_eq!(host.claim(), None);
}

#[test]
fn retry_does_not_release_the_barrier() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, CHAT_A, 2);
    host.drive();
    host.reply(503, None, None);
    assert!(host.out.finish.is_empty());
    assert!(host.queue.take_finish().is_none());
    assert_eq!(host.claim(), None);
}

#[test]
fn stale_reply_is_fenced() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    let send = host.out.send[0].clone();
    let mut stale = HostOutcome::plain(
        send.req_id,
        yomi_prim::CancelGen::default(),
        HostResult::Http {
            status: 201,
            body: Vec::new(),
            etag: None,
        },
    );
    stale.upload_url = Some("/v1/uploads/1".into());
    host.queue.note_outcome(&stale);
    host.machine.on_outcome(stale, 1, 0, &mut host.out);
    let row = host.store.read_tx(|rx| rx.upload_row(1)).unwrap().unwrap();
    assert!(row.upload_url.is_none());
}

#[test]
fn outbox_raise_and_clear_control_the_parent_barrier() {
    let mut host = Host::new();
    enqueue_msg(&mut host.store, CHAT_A, 2);
    enqueue_msg(&mut host.store, CHAT_B, 3);
    host.store
        .write_tx(|tx| OutboxWorker::raise_send_barrier(tx, key(CHAT_A)))
        .unwrap();
    assert_eq!(host.claim(), Some(CHAT_B));
    assert_eq!(host.claim(), None);
    host.store
        .write_tx(|tx| OutboxWorker::clear_send_barrier(tx, key(CHAT_A)))
        .unwrap();
    assert_eq!(host.claim(), Some(CHAT_A));
}

#[test]
fn upload_chunks_never_carry_bytes() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    host.reply(200, Some(0), None);
    host.drive();
    assert_eq!(host.out.send[0].method, HttpMethod::Patch);
    assert!(matches!(
        host.out.send[0].body,
        RequestBody::BlobSlice { .. }
    ));
}
