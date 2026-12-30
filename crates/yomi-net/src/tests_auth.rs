use alloc::vec::Vec;

use crate::tests_support::{anonymous, ready, session};
use crate::{
    AuthClass, FinishKind, HostOutcome, HostResult, NetMachine, NetOut, RecoverKind, RecoverResult,
};

fn classified(
    req_id: u64,
    send: &crate::HttpRequestEffect,
    status: u16,
    auth: AuthClass,
) -> HostOutcome {
    HostOutcome {
        req_id,
        cancel_gen: send.cancel_gen,
        session_gen: send.session_gen,
        retry_after_ms: None,
        auth,
        result: HostResult::Http {
            status,
            body: Vec::new(),
            etag: None,
        },
    }
}

#[test]
fn twenty_expired_calls_start_one_refresh() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    for req in 1..=20 {
        machine.submit(session(req), 0, &mut out).unwrap();
    }
    assert_eq!(out.send.len(), 20);
    let sends = out.send.clone();
    out.clear();
    for send in &sends {
        machine.on_outcome(
            classified(send.req_id, send, 401, AuthClass::RefreshCredentials),
            1,
            0,
            &mut out,
        );
    }
    assert_eq!(
        out.recover.as_ref().map(|recover| recover.kind),
        Some(RecoverKind::Refresh)
    );
    assert!(out.finish.is_empty());
    let recover = out.recover.expect("recover");
    out.clear();
    machine.submit(session(21), 1, &mut out).unwrap();
    machine.submit(anonymous(22), 1, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].req_id, 22);
    out.clear();
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            session_gen: recover.session_gen,
            ok: true,
        },
        2,
        &mut out,
    );
    assert_eq!(out.send.len(), 21);
}

#[test]
fn restart_is_distinct_from_refresh() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(30), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(30, &send, 401, AuthClass::RestartSession),
        1,
        0,
        &mut out,
    );
    assert_eq!(
        out.recover.as_ref().map(|recover| recover.kind),
        Some(RecoverKind::Restart)
    );
}

#[test]
fn not_auth_and_bare_401_stay_domain_errors() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(31), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(31, &send, 403, AuthClass::NotAuth),
        1,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(out.finish[0].status, 403);

    out.clear();
    machine.submit(session(32), 2, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(32, &send, 401, AuthClass::NotAuth),
        3,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert_eq!(out.finish[0].status, 401);
}

#[test]
fn second_auth_failure_after_recovery_finishes() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(33), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(33, &send, 401, AuthClass::RefreshCredentials),
        1,
        0,
        &mut out,
    );
    let recover = out.recover.expect("recover");
    out.clear();
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            session_gen: recover.session_gen,
            ok: true,
        },
        2,
        &mut out,
    );
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(33, &send, 401, AuthClass::RefreshCredentials),
        3,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert_eq!(out.finish[0].kind, FinishKind::Http);
}

#[test]
fn late_auth_failure_resends_without_a_second_recovery() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(34), 0, &mut out).unwrap();
    machine.submit(session(35), 0, &mut out).unwrap();
    let first = out.send[0].clone();
    let late = out.send[1].clone();
    out.clear();
    machine.on_outcome(
        classified(34, &first, 401, AuthClass::RefreshCredentials),
        1,
        0,
        &mut out,
    );
    let recover = out.recover.expect("recover");
    out.clear();
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            session_gen: recover.session_gen,
            ok: true,
        },
        2,
        &mut out,
    );
    out.clear();
    machine.on_outcome(
        classified(35, &late, 401, AuthClass::RefreshCredentials),
        3,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].req_id, 35);
}

#[test]
fn recovery_failure_and_deadline_finish_parked_calls() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(36), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(36, &send, 401, AuthClass::RefreshCredentials),
        1,
        0,
        &mut out,
    );
    let recover = out.recover.expect("recover");
    out.clear();
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            session_gen: recover.session_gen,
            ok: false,
        },
        2,
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Http);

    out.clear();
    machine.submit(session(37), 3, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(37, &send, 401, AuthClass::RefreshCredentials),
        4,
        0,
        &mut out,
    );
    let due = machine.next_due_ms().expect("deadline");
    out.clear();
    machine.tick(due, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Timeout);
}

#[test]
fn stale_recovery_result_is_dropped() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(38), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(38, &send, 401, AuthClass::RefreshCredentials),
        1,
        0,
        &mut out,
    );
    let recover = out.recover.expect("recover");
    out.clear();
    machine.reset_session(&mut out);
    machine.set_session_live(true, 2, &mut out);
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            session_gen: recover.session_gen,
            ok: true,
        },
        3,
        &mut out,
    );
    assert!(out.send.is_empty());
}

#[test]
fn stale_session_response_is_dropped() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(39), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    machine.reset_session(&mut out);
    ready(&mut machine);
    out.clear();
    machine.submit(session(39), 1, &mut out).unwrap();
    let fresh = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(39, &send, 200, AuthClass::NotAuth),
        2,
        0,
        &mut out,
    );
    assert!(out.finish.is_empty());
    machine.on_outcome(
        classified(39, &fresh, 200, AuthClass::NotAuth),
        3,
        0,
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Ok);
}

#[test]
fn requires_user_does_not_recover_or_end_the_session() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(41), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(41, &send, 401, AuthClass::RequiresUser),
        1,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    out.clear();
    machine.submit(session(42), 2, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
}
