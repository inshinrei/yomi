#![cfg(test)]

use yomi_net::{
    HostOutcome, HostResult, HttpMethod, NetMachine, NetOut, RequestBody, UploadAck, UploadEnd,
    UploadQueue,
};
use yomi_storage::StoragePort;

use super::upload_host::{CHAT_A, CHAT_B, Host, MSG_A, MSG_A2, MSG_B, enqueue_msg};

#[test]
fn same_chat_sends_park_while_other_chats_send() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
    enqueue_msg(&mut host.store, MSG_B, CHAT_B, 3);
    enqueue_msg(&mut host.store, MSG_A2, CHAT_A, 4);
    assert_eq!(host.claim(), Some(MSG_B));
    assert_eq!(host.claim(), None);
    host.finish_upload();
    assert_eq!(host.claim(), Some(MSG_A));
    assert_eq!(host.claim(), Some(MSG_A2));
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
    assert_eq!(row.acked_offset, 8);
    assert_eq!(row.parent_local, CHAT_A);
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
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
    enqueue_msg(&mut host.store, MSG_B, CHAT_B, 3);
    host.queue = UploadQueue::default();
    host.store.read_tx(|rx| host.queue.restore(rx)).unwrap();
    assert_eq!(
        host.store.read_tx(|rx| rx.active_uploads()).unwrap().len(),
        1
    );
    assert_eq!(host.claim(), Some(MSG_B));
    assert_eq!(host.claim(), None);
}

#[test]
fn earlier_same_chat_send_is_not_parked() {
    let mut host = Host::new();
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, MSG_A2, CHAT_A, 4);
    assert_eq!(host.claim(), Some(MSG_A));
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
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
    host.drive();
    host.reply(404, None, None);
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Failed)
    );
    assert_eq!(host.claim(), Some(MSG_A));
}

#[test]
fn cancel_releases_barrier() {
    let mut host = Host::new();
    let id = host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
    host.drive();
    host.out.clear();
    host.store
        .write_tx(|tx| {
            host.queue
                .cancel(tx, &mut host.machine, id, 1, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Cancelled)
    );
    assert_eq!(host.claim(), Some(MSG_A));
}

#[test]
fn cancel_after_direct_offline_releases_the_barrier() {
    let mut host = Host::new();
    let id = host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
    host.drive();
    host.out.clear();
    host.machine.set_online(false, 1, &mut host.out);
    host.store
        .write_tx(|tx| {
            host.queue
                .cancel(tx, &mut host.machine, id, 1, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Cancelled)
    );
    assert_eq!(host.claim(), Some(MSG_A));
}

#[test]
fn offline_keeps_barrier_and_does_not_finish() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
    host.drive();
    host.out.clear();
    host.machine.set_online(false, 1, &mut host.out);
    assert!(host.queue.take_finish().is_none());
    assert_eq!(host.claim(), None);
    assert_eq!(host.queue.next_due_ms(&host.machine, 1), None);
}

#[test]
fn retry_does_not_release_the_barrier() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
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
    let stale = HostOutcome {
        req_id: send.req_id,
        cancel_gen: yomi_prim::CancelGen::default(),
        retry_after_ms: None,
        auth: yomi_net::AuthClass::NotAuth,
        result: HostResult::Http {
            status: 201,
            body: Vec::new(),
            etag: None,
        },
        upload: Some(UploadAck {
            offset: None,
            url: Some("/v1/uploads/1".into()),
        }),
    };
    host.out.clear();
    host.store
        .write_tx(|tx| {
            host.queue
                .on_outcome(tx, &mut host.machine, stale, 1, 0, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    let row = host.store.read_tx(|rx| rx.upload_row(1)).unwrap().unwrap();
    assert!(row.upload_url.is_none());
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
