#![cfg(test)]

use yomi_net::{FinishKind, HttpMethod, NetMachine, NetOut, RequestBody, RequestScope, UploadEnd};
use yomi_storage::StoragePort;

use super::upload_host::{CHAT_A, CHAT_B, Host};

#[test]
fn query_without_offset_stalls_then_fails() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.stall_until_fail();
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind).or_else(|| {
            host.drive();
            host.queue.take_finish().map(|done| done.kind)
        }),
        Some(UploadEnd::Failed)
    );
}

#[test]
fn chunk_ack_without_progress_fails_after_the_limit() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    host.reply(200, Some(0), None);
    host.drive();
    assert_eq!(host.out.send[0].method, HttpMethod::Patch);
    host.reply(204, Some(0), None);
    for _ in 0..12 {
        if host.store.read_tx(|rx| rx.upload_row(1)).unwrap().is_none() {
            break;
        }
        host.drive();
        if host.out.send.is_empty() {
            host.now_ms = host
                .queue
                .next_due_ms(&host.machine, host.now_ms)
                .unwrap_or(host.now_ms + 1);
            continue;
        }
        match host.out.send[0].method {
            HttpMethod::Head => host.reply(200, Some(0), None),
            HttpMethod::Patch => host.reply(204, Some(0), None),
            _ => panic!("unexpected upload method"),
        }
    }
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Failed)
    );
}

#[test]
fn chunk_200_without_offset_stalls_then_fails() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    host.reply(200, Some(0), None);
    host.drive();
    assert_eq!(host.out.send[0].method, HttpMethod::Patch);
    host.reply(200, None, None);
    host.stall_until_fail();
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Failed)
    );
}

#[test]
fn conflict_without_offset_stalls_then_fails() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    host.reply(200, Some(0), None);
    host.drive();
    host.reply(409, None, None);
    host.stall_until_fail();
    assert!(
        host.queue.take_finish().map(|done| done.kind) == Some(UploadEnd::Failed) || {
            host.drive();
            host.queue.take_finish().map(|done| done.kind) == Some(UploadEnd::Failed)
        }
    );
}

#[test]
fn foreign_location_sends_without_session_scope() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("https://cdn.example/blob/1"));
    host.drive();
    assert_eq!(host.out.send[0].scope, RequestScope::Anonymous);
    assert_eq!(host.out.send[0].url.as_str(), "https://cdn.example/blob/1");
}

#[test]
fn same_origin_location_keeps_session_scope() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("https://api.example/v1/uploads/1"));
    host.drive();
    assert_eq!(host.out.send[0].scope, RequestScope::Session);
}

#[test]
fn app_submit_in_the_upload_req_range_is_rejected() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    let call = yomi_net::HttpCall {
        req_id: yomi_net::UPLOAD_REQ_BASE + 9,
        method: HttpMethod::Get,
        target: yomi_net::Target::Anonymous("https://api.example/x".into()),
        headers: Default::default(),
        body: RequestBody::Bytes(Vec::new()),
        timeout_ms: 0,
        retry: yomi_net::RetryLimit::ExtraTries(0),
        dedupe: None,
        endpoint: None,
    };
    assert_eq!(
        machine.submit(call, 0, &mut out),
        Err(yomi_net::NetError::Reserved)
    );
}

#[test]
fn each_attempt_uses_a_fresh_req_id() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    let first = host.out.send[0].req_id;
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    let second = host.out.send[0].req_id;
    assert_ne!(first, second);
    assert!(first >= yomi_net::UPLOAD_REQ_BASE);
    assert!(second >= yomi_net::UPLOAD_REQ_BASE);
}

#[test]
fn drive_submits_the_next_job_after_the_first_completes() {
    let mut host = Host::new();
    let first = host.start_upload(CHAT_A, 16);
    host.store
        .write_tx(|tx| tx.ack_upload(first, 16, None))
        .unwrap();
    host.start_upload(CHAT_B, 16);
    host.drive();
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Complete)
    );
    assert_eq!(host.out.send.len(), 1);
}

#[test]
fn bad_stored_url_fails_that_upload_and_drives_the_next() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.start_upload(CHAT_B, 16);
    host.store.uploads[0].create_url = "ftp://files.example/x".into();
    host.drive();
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Failed)
    );
    assert_eq!(host.out.send.len(), 1);
    assert!(host.store.read_tx(|rx| rx.upload_row(2)).unwrap().is_some());
}

#[test]
fn full_submit_requeues_the_upload() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    for req_id in 1..=64 {
        let call = yomi_net::HttpCall {
            req_id,
            method: HttpMethod::Get,
            target: yomi_net::Target::Anonymous("https://api.example/x".into()),
            headers: Default::default(),
            body: RequestBody::Bytes(Vec::new()),
            timeout_ms: 0,
            retry: yomi_net::RetryLimit::ExtraTries(0),
            dedupe: None,
            endpoint: None,
        };
        host.machine.submit(call, 1, &mut host.out).unwrap();
    }
    host.drive();
    assert!(host.queue.take_finish().is_none());
    assert!(host.store.read_tx(|rx| rx.upload_row(1)).unwrap().is_some());
    let due = host.queue.next_due_ms(&host.machine, host.now_ms).unwrap();
    assert!(due > host.now_ms);
}

#[test]
fn app_finish_with_req_id_zero_does_not_touch_uploads() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    let call = yomi_net::HttpCall {
        req_id: 0,
        method: HttpMethod::Get,
        target: yomi_net::Target::Anonymous("https://api.example/x".into()),
        headers: Default::default(),
        body: RequestBody::Bytes(Vec::new()),
        timeout_ms: 0,
        retry: yomi_net::RetryLimit::ExtraTries(0),
        dedupe: None,
        endpoint: None,
    };
    host.out.clear();
    host.machine.submit(call, 1, &mut host.out).unwrap();
    let send = host.out.send[0].clone();
    host.deliver(&send, 200, None, None);
    assert!(host.queue.take_finish().is_none());
    assert!(host.store.read_tx(|rx| rx.upload_row(1)).unwrap().is_some());
    host.drive();
    assert_eq!(host.out.send.len(), 1);
}

#[test]
fn offline_finish_does_not_schedule_an_immediate_poll() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.out.clear();
    host.store
        .write_tx(|tx| {
            host.queue
                .set_online(tx, &mut host.machine, false, 1, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert_eq!(host.out.finish[0].kind, FinishKind::Offline);
    assert_eq!(host.queue.next_due_ms(&host.machine, 1), None);
    host.store
        .write_tx(|tx| {
            host.queue
                .set_online(tx, &mut host.machine, true, 2, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    host.drive();
    assert_eq!(host.out.send.len(), 1);
}
