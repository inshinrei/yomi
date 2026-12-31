#![cfg(test)]

use yomi_net::{AuthClass, HostOutcome, HostResult, RecoverResult, UploadEnd};
use yomi_storage::{BlobId, StoragePort, UPLOAD_JOB_CAP};

use super::upload_host::{CHAT_A, Host};

#[test]
fn paused_drive_then_resume_sends_once() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.store
        .write_tx(|tx| {
            host.queue
                .set_paused(tx, &mut host.machine, true, 1, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    host.drive();
    host.drive();
    assert!(host.out.send.is_empty());
    host.store
        .write_tx(|tx| {
            host.queue
                .set_paused(tx, &mut host.machine, false, 1, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    host.drive();
    assert_eq!(host.out.send.len(), 1);
}

#[test]
fn auth_recovery_resend_accepts_the_new_attempt() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    let send = host.out.send[0].clone();
    let outcome = HostOutcome {
        req_id: send.req_id,
        cancel_gen: send.cancel_gen,
        retry_after_ms: None,
        auth: AuthClass::RefreshCredentials,
        result: HostResult::Http {
            status: 401,
            body: Vec::new(),
            etag: None,
        },
        upload: None,
    };
    host.out.clear();
    host.store
        .write_tx(|tx| {
            host.queue
                .on_outcome(tx, &mut host.machine, outcome, 1, 0, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    let recover = host.out.recover.expect("recover");
    host.out.clear();
    host.store
        .write_tx(|tx| {
            host.queue
                .on_recover(
                    tx,
                    &mut host.machine,
                    RecoverResult {
                        recover_id: recover.recover_id,
                        ok: true,
                    },
                    2,
                    &mut host.out,
                )
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert_eq!(host.out.send.len(), 1);
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    let row = host.store.read_tx(|rx| rx.upload_row(1)).unwrap().unwrap();
    assert!(row.upload_url.is_some());
}

#[test]
fn reset_and_offline_release_the_attempt() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.out.clear();
    host.store
        .write_tx(|tx| {
            host.queue
                .reset_session(tx, &mut host.machine, 1, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert!(host.store.read_tx(|rx| rx.upload_row(1)).unwrap().is_some());
    host.machine.set_session_live(true, 2, &mut host.out);
    host.drive();
    assert_eq!(host.out.send.len(), 1);
}

#[test]
fn repeated_conflict_at_the_same_offset_fails() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    host.reply(200, Some(0), None);
    for _ in 0..6 {
        host.drive();
        if host.store.read_tx(|rx| rx.upload_row(1)).unwrap().is_none() {
            break;
        }
        if host.out.send.is_empty() {
            host.now_ms = host
                .queue
                .next_due_ms(&host.machine, host.now_ms)
                .unwrap_or(host.now_ms + 1);
            continue;
        }
        host.reply(409, Some(0), None);
    }
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Failed)
    );
}

#[test]
fn offset_above_total_fails_create_and_conflict() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(99), Some("/v1/uploads/1"));
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Failed)
    );

    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.drive();
    host.reply(201, Some(0), Some("/v1/uploads/1"));
    host.drive();
    host.reply(200, Some(0), None);
    host.drive();
    host.reply(409, Some(99), None);
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(UploadEnd::Failed)
    );
}

#[test]
fn zero_byte_upload_is_rejected() {
    let mut host = Host::new();
    let err = host.store.write_tx(|tx| {
        host.queue
            .enqueue(
                tx,
                &yomi_net::UploadSpec {
                    parent: super::upload_host::key(CHAT_A),
                    blob: BlobId([1; 16]),
                    total_bytes: 0,
                    chunk_bytes: 8,
                    create_url: "/v1/uploads".into(),
                },
                1,
            )
            .map_err(|_| yomi_storage::StorageError::Constraint)
    });
    assert!(err.is_err());
    let stored = host.store.write_tx(|tx| {
        tx.insert_upload(&yomi_storage::UploadInsert {
            parent_kind: 1,
            parent_local: CHAT_A,
            blob: BlobId([1; 16]),
            total_bytes: 0,
            chunk_bytes: 8,
            create_url: "/v1/uploads",
            now_ms: 1,
        })
    });
    assert!(stored.is_err());
}

#[test]
fn finish_buffer_drops_the_oldest_when_full() {
    let mut host = Host::new();
    for _ in 0..=UPLOAD_JOB_CAP {
        let id = host.start_upload(CHAT_A, 16);
        host.store
            .write_tx(|tx| tx.ack_upload(id, 16, None))
            .unwrap();
        host.drive();
    }
    let first = host.queue.take_finish().expect("finish");
    assert_eq!(first.upload_id, 2);
}
