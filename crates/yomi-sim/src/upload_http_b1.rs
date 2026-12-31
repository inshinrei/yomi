#![cfg(test)]

use yomi_net::{AuthClass, HostOutcome, HostResult, RecoverResult};
use yomi_storage::StoragePort;

use super::upload_host::{CHAT_A, Host, MSG_A, enqueue_msg};

fn assert_gated_then_one_send(host: &mut Host) {
    host.drive();
    assert!(host.out.send.is_empty());
    assert_eq!(host.queue.next_due_ms(&host.machine, host.now_ms), None);
}

#[test]
fn session_down_is_not_due_until_the_session_returns() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.machine.set_session_live(false, 1, &mut host.out);
    assert_gated_then_one_send(&mut host);
    host.machine.set_session_live(true, 1, &mut host.out);
    host.drive();
    assert_eq!(host.out.send.len(), 1);
}

#[test]
fn missing_api_base_is_not_due_until_the_base_returns() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.machine.set_api_base(None, 1, &mut host.out);
    assert_gated_then_one_send(&mut host);
    host.machine
        .set_api_base(Some("https://api.example".into()), 1, &mut host.out);
    host.drive();
    assert_eq!(host.out.send.len(), 1);
}

#[test]
fn recovery_hold_is_not_due_until_recovery_succeeds() {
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
    host.drive();
    assert!(host.out.send.is_empty());
    assert_eq!(host.queue.next_due_ms(&host.machine, host.now_ms), None);
    host.machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            ok: true,
        },
        2,
        &mut host.out,
    );
    assert_eq!(host.out.send.len(), 1);
}

#[test]
fn reset_session_is_not_due_while_the_session_stays_down() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    host.machine.reset_session(&mut host.out);
    assert_gated_then_one_send(&mut host);
    host.machine.set_session_live(true, 1, &mut host.out);
    host.drive();
    assert_eq!(host.out.send.len(), 1);
}

#[test]
fn direct_machine_lifecycle_resends_once_and_releases_the_barrier() {
    let mut host = Host::new();
    host.start_upload(CHAT_A, 16);
    enqueue_msg(&mut host.store, MSG_A, CHAT_A, 2);
    host.drive();
    host.out.clear();
    host.machine.set_online(false, 1, &mut host.out);
    host.drive();
    assert!(host.out.send.is_empty());
    host.machine.set_online(true, 2, &mut host.out);
    host.drive();
    assert_eq!(host.out.send.len(), 1);

    host.out.clear();
    host.machine.reset_session(&mut host.out);
    host.drive();
    assert!(host.out.send.is_empty());
    host.machine.set_session_live(true, 3, &mut host.out);
    host.drive();
    assert_eq!(host.out.send.len(), 1);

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
                .on_outcome(tx, &mut host.machine, outcome, 3, 0, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    let recover = host.out.recover.expect("recover");
    host.out.clear();
    host.machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            ok: false,
        },
        4,
        &mut host.out,
    );
    host.store
        .write_tx(|tx| {
            host.queue
                .drive(tx, &mut host.machine, 4, &mut host.out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert_eq!(
        host.queue.take_finish().map(|done| done.kind),
        Some(yomi_net::UploadEnd::Failed)
    );
    assert_eq!(host.claim(), Some(MSG_A));
}
