use alloc::vec::Vec;

use crate::tests_support::{anonymous, http, ready};
use crate::{
    FinishKind, FlightKey, HostOutcome, HostResult, HttpMethod, NetError, NetMachine, NetOut,
};

fn keyed(req_id: u64, key: u64) -> crate::HttpCall {
    let mut call = anonymous(req_id);
    call.dedupe = Some(FlightKey(key));
    call
}

#[test]
fn followers_share_one_send_and_one_finish_each() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(1, 7), 0, &mut out).unwrap();
    machine.submit(keyed(2, 7), 0, &mut out).unwrap();
    machine.submit(keyed(3, 7), 0, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].req_id, 1);
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(http(1, cancel_gen, 200), 1, 0, &mut out);
    assert_eq!(out.finish.len(), 3);
    let mut ids: Vec<u64> = out.finish.iter().map(|finish| finish.req_id).collect();
    ids.sort_unstable();
    assert_eq!(ids, [1, 2, 3]);
    assert!(
        out.finish
            .iter()
            .all(|finish| finish.kind == FinishKind::Ok)
    );
}

#[test]
fn post_key_sends_once() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut first = keyed(4, 8);
    first.method = HttpMethod::Post;
    let mut second = keyed(5, 8);
    second.method = HttpMethod::Post;
    machine.submit(first, 0, &mut out).unwrap();
    machine.submit(second, 0, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].req_id, 4);
    assert_eq!(out.send[0].method, HttpMethod::Post);
}

#[test]
fn cancel_leader_keeps_followers_and_the_wire() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(6, 9), 0, &mut out).unwrap();
    machine.submit(keyed(7, 9), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.cancel(6, &mut out);
    assert!(out.abort.is_empty());
    assert_eq!(out.finish[0].req_id, 6);
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);
    out.clear();
    machine.on_outcome(http(6, cancel_gen, 200), 1, 0, &mut out);
    assert_eq!(out.finish.len(), 1);
    assert_eq!(out.finish[0].req_id, 7);
    assert_eq!(out.finish[0].kind, FinishKind::Ok);
}

#[test]
fn last_waiter_cancel_aborts_the_wire() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(8, 10), 0, &mut out).unwrap();
    machine.submit(keyed(9, 10), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    machine.cancel(8, &mut out);
    out.clear();
    machine.cancel(9, &mut out);
    assert_eq!(out.abort[0].req_id, 8);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert_eq!(out.finish[0].req_id, 9);
}

#[test]
fn follower_duplicate_req_id_is_rejected() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(10, 11), 0, &mut out).unwrap();
    assert_eq!(
        machine.submit(keyed(10, 11), 0, &mut out),
        Err(NetError::Duplicate)
    );
}

#[test]
fn offline_finishes_every_waiter() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(11, 12), 0, &mut out).unwrap();
    machine.submit(keyed(12, 12), 0, &mut out).unwrap();
    out.clear();
    machine.set_online(false, 1, &mut out);
    assert_eq!(out.finish.len(), 2);
    assert!(
        out.finish
            .iter()
            .all(|finish| finish.kind == FinishKind::Offline)
    );
}

#[test]
fn reset_session_clears_dedupe_waiters() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut leader = keyed(13, 13);
    leader.target = crate::Target::Session("/v1/ping".into());
    let mut follower = keyed(14, 13);
    follower.target = crate::Target::Session("/v1/ping".into());
    machine.submit(leader, 0, &mut out).unwrap();
    machine.submit(follower, 0, &mut out).unwrap();
    out.clear();
    machine.reset_session(&mut out);
    assert_eq!(out.finish.len(), 2);
    assert!(
        out.finish
            .iter()
            .all(|finish| finish.kind == FinishKind::Cancelled)
    );
}

#[test]
fn leader_cancel_in_retry_keeps_backoff() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(20, 20), 0, &mut out).unwrap();
    machine.submit(keyed(21, 20), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(http(20, cancel_gen, 503), 0, 0, &mut out);
    let due = machine.next_due_ms().expect("retry");
    machine.cancel(20, &mut out);
    assert_eq!(machine.next_due_ms(), Some(due));
    out.clear();
    machine.tick(due, 0, &mut out);
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].req_id, 20);
}

#[test]
fn leader_cancel_in_parked_keeps_recovery() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut leader = keyed(22, 22);
    leader.target = crate::Target::Session("/v1/ping".into());
    let mut follower = keyed(23, 22);
    follower.target = crate::Target::Session("/v1/ping".into());
    machine.submit(leader, 0, &mut out).unwrap();
    machine.submit(follower, 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 22,
            cancel_gen: send.cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::RefreshCredentials,
            result: HostResult::Http {
                status: 401,
                body: Vec::new(),
                etag: None,
            },
            upload_offset: None,
            upload_url: None,
        },
        1,
        0,
        &mut out,
    );
    let recover = out.recover.expect("recover");
    machine.cancel(22, &mut out);
    out.clear();
    machine.on_recover(
        crate::RecoverResult {
            recover_id: recover.recover_id,
            ok: true,
        },
        2,
        &mut out,
    );
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].req_id, 22);
}

#[test]
fn second_cancel_of_cancelled_leader_after_retry_is_noop() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(24, 24), 0, &mut out).unwrap();
    machine.submit(keyed(25, 24), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    machine.cancel(24, &mut out);
    out.clear();
    machine.on_outcome(http(24, cancel_gen, 503), 0, 0, &mut out);
    machine.cancel(24, &mut out);
    assert!(out.finish.is_empty());
    let due = machine.next_due_ms().expect("retry");
    machine.tick(due, 0, &mut out);
    assert_eq!(out.send[0].req_id, 24);
}

#[test]
fn anonymous_flights_survive_reset() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(26, 26), 0, &mut out).unwrap();
    machine.submit(keyed(27, 26), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.reset_session(&mut out);
    assert!(out.finish.is_empty());
    machine.on_outcome(http(26, cancel_gen, 200), 1, 0, &mut out);
    assert_eq!(out.finish.len(), 2);
}

#[test]
fn same_key_after_reset_starts_a_fresh_session_leader() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut first = keyed(28, 28);
    first.target = crate::Target::Session("/v1/ping".into());
    machine.submit(first, 0, &mut out).unwrap();
    machine.reset_session(&mut out);
    ready(&mut machine);
    out.clear();
    let mut second = keyed(29, 28);
    second.target = crate::Target::Session("/v1/ping".into());
    machine.submit(second, 1, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].req_id, 29);
}

#[test]
fn session_and_anonymous_keys_do_not_share_a_flight() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut session_call = keyed(30, 30);
    session_call.target = crate::Target::Session("/v1/ping".into());
    machine.submit(session_call, 0, &mut out).unwrap();
    machine.submit(keyed(31, 30), 0, &mut out).unwrap();
    assert_eq!(out.send.len(), 2);
}

#[test]
fn failure_reaches_every_waiter() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(keyed(15, 14), 0, &mut out).unwrap();
    machine.submit(keyed(16, 14), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 15,
            cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Http {
                status: 404,
                body: Vec::new(),
                etag: None,
            },
            upload_offset: None,
            upload_url: None,
        },
        1,
        0,
        &mut out,
    );
    assert_eq!(out.finish.len(), 2);
    assert!(
        out.finish
            .iter()
            .all(|finish| finish.kind == FinishKind::Http)
    );
}
