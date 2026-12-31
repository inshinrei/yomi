use crate::tests_support::{classified, ready, session};
use crate::{AuthClass, FinishKind, HostOutcome, HostResult, NetMachine, NetOut, RecoverResult};

#[test]
fn late_failure_after_failed_recovery_does_not_start_another() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(50), 0, &mut out).unwrap();
    machine.submit(session(51), 0, &mut out).unwrap();
    let first = out.send[0].clone();
    let late = out.send[1].clone();
    out.clear();
    machine.on_outcome(
        classified(50, &first, 401, AuthClass::RefreshCredentials),
        1,
        0,
        &mut out,
    );
    let recover = out.recover.expect("recover");
    out.clear();
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            ok: false,
        },
        2,
        &mut out,
    );
    out.clear();
    machine.on_outcome(
        classified(51, &late, 401, AuthClass::RefreshCredentials),
        3,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert_eq!(out.finish[0].kind, FinishKind::Auth);
}

#[test]
fn calls_submitted_during_failed_recovery_finish() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(52), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(52, &send, 401, AuthClass::RefreshCredentials),
        1,
        0,
        &mut out,
    );
    let recover = out.recover.expect("recover");
    machine.submit(session(53), 1, &mut out).unwrap();
    assert!(out.send.is_empty());
    out.clear();
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            ok: false,
        },
        2,
        &mut out,
    );
    assert_eq!(out.finish.len(), 2);
    assert!(
        out.finish
            .iter()
            .all(|finish| finish.kind == FinishKind::Auth)
    );
}

#[test]
fn auth_failure_inside_http_200_starts_recovery() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(54), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    let mut outcome = classified(54, &send, 200, AuthClass::RefreshCredentials);
    if let HostResult::Http { body, .. } = &mut outcome.result {
        *body = b"expired".to_vec();
    }
    machine.on_outcome(outcome, 1, 0, &mut out);
    let recover = out.recover.expect("recover");
    assert!(out.finish.is_empty());
    out.clear();
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            ok: false,
        },
        2,
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Auth);
    assert_eq!(out.finish[0].status, 200);
    assert_eq!(out.finish[0].body, b"expired");
}

#[test]
fn recovery_resend_does_not_spend_retry_budget() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut call = session(55);
    call.retry = crate::RetryLimit::ExtraTries(1);
    machine.submit(call, 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        classified(55, &send, 401, AuthClass::RefreshCredentials),
        1,
        0,
        &mut out,
    );
    let recover = out.recover.expect("recover");
    out.clear();
    machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            ok: true,
        },
        2,
        &mut out,
    );
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        crate::tests_support::http(55, send.cancel_gen, 503),
        3,
        0,
        &mut out,
    );
    assert!(out.finish.is_empty());
    let due = machine.next_due_ms().expect("retry");
    machine.tick(due, 0, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn transport_auth_class_is_ignored() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut call = session(56);
    call.retry = crate::RetryLimit::ExtraTries(0);
    machine.submit(call, 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 56,
            cancel_gen: send.cancel_gen,
            retry_after_ms: None,
            auth: AuthClass::RefreshCredentials,
            result: HostResult::Transport,
            upload_offset: None,
            upload_url: None,
        },
        1,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert_eq!(out.finish[0].kind, FinishKind::Transport);
}

#[test]
fn paused_auth_failure_holds_recovery_until_resume() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(60), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    machine.set_paused(true, 1, &mut out);
    out.clear();
    machine.on_outcome(
        classified(60, &send, 401, AuthClass::RefreshCredentials),
        2,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert!(machine.next_due_ms().is_none());
    machine.submit(session(61), 3, &mut out).unwrap();
    assert!(out.send.is_empty());
    machine.set_paused(false, 10, &mut out);
    let recover = out.recover.expect("recover");
    assert_eq!(recover.kind, crate::RecoverKind::Refresh);
    assert_eq!(machine.next_due_ms(), Some(10 + 30_000));
    assert!(out.send.is_empty());
}

#[test]
fn session_pause_holds_recovery_until_live() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(62), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    machine.set_session_live(false, 1, &mut out);
    out.clear();
    machine.on_outcome(
        classified(62, &send, 401, AuthClass::RefreshCredentials),
        2,
        0,
        &mut out,
    );
    assert!(out.recover.is_none());
    assert!(machine.next_due_ms().is_none());
    machine.submit(session(63), 3, &mut out).unwrap();
    assert!(out.send.is_empty());
    machine.set_session_live(true, 20, &mut out);
    assert!(out.recover.is_some());
    assert_eq!(machine.next_due_ms(), Some(20 + 30_000));
    assert!(out.send.is_empty());
}

#[test]
fn reset_and_offline_drop_pending_recovery() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(64), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    machine.set_paused(true, 1, &mut out);
    out.clear();
    machine.on_outcome(
        classified(64, &send, 401, AuthClass::RefreshCredentials),
        2,
        0,
        &mut out,
    );
    machine.reset_session(&mut out);
    machine.set_paused(false, 3, &mut out);
    ready(&mut machine);
    out.clear();
    machine.submit(session(65), 4, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
    assert!(out.recover.is_none());

    let send = out.send[0].clone();
    machine.set_paused(true, 5, &mut out);
    out.clear();
    machine.on_outcome(
        classified(65, &send, 401, AuthClass::RefreshCredentials),
        6,
        0,
        &mut out,
    );
    machine.set_online(false, 7, &mut out);
    machine.set_online(true, 8, &mut out);
    machine.set_paused(false, 9, &mut out);
    ready(&mut machine);
    out.clear();
    machine.submit(session(66), 10, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
    assert!(out.recover.is_none());
}
