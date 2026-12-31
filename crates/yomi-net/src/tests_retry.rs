use crate::tests_support::{anonymous, http, ready, send_gen, session};
use crate::{
    ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HostResult, NetMachine, NetOut, RetryConfig,
};

#[test]
fn retry_schedule_is_1s_2s_4s_then_8s_cap() {
    let mut machine = NetMachine::new(RetryConfig {
        extra_tries: 5,
        ..RetryConfig::DEFAULT
    });
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(11), 0, &mut out).unwrap();
    let mut now = 0u64;
    let delays = [1_000u64, 2_000, 4_000, 8_000, 8_000];
    for delay in delays {
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(11, cancel_gen, 503), now, 0, &mut out);
        assert_eq!(machine.next_due_ms(), Some(now + delay));
        machine.tick(now + delay - 1, 0, &mut out);
        assert!(out.send.is_empty());
        now += delay;
        machine.tick(now, 0, &mut out);
        assert_eq!(out.send.len(), 1);
    }
}

#[test]
fn jitter_subtracts_a_specific_fraction() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(12), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(12, cancel_gen, 503), 0, 100, &mut out);
    assert_eq!(machine.next_due_ms(), Some(900));
    machine.tick(899, 0, &mut out);
    assert!(out.send.is_empty());
}

#[test]
fn three_extra_tries_then_finish_with_the_last_cause() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(13), 0, &mut out).unwrap();
    let mut now = 0u64;
    for attempt in 0..4 {
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(13, cancel_gen, 503), now, 0, &mut out);
        if attempt < 3 {
            assert!(out.finish.is_empty());
            now = machine.next_due_ms().expect("retry");
            machine.tick(now, 0, &mut out);
            assert_eq!(out.send.len(), 1);
        }
    }
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(out.finish[0].status, 503);
}

#[test]
fn fourth_failure_leaves_health_available_and_fifth_trips() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    for req in 20..24 {
        machine.submit(anonymous(req), 0, &mut out).unwrap();
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(req, cancel_gen, 503), req, 0, &mut out);
        machine.cancel(req, &mut out);
        out.clear();
    }
    assert_eq!(machine.health(), ApiHealth::Available);
    machine.submit(anonymous(24), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(24, cancel_gen, 503), 24, 0, &mut out);
    assert_eq!(machine.health(), ApiHealth::Unavailable);
    machine.cancel(24, &mut out);
    out.clear();
    machine.submit(anonymous(25), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(25, cancel_gen, 200), 25, 0, &mut out);
    assert_eq!(machine.health(), ApiHealth::Available);
}

#[test]
fn transport_timeout_and_invalid_status_are_retryable() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(30), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 30,
            cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Transport,
            upload_offset: None,
            upload_url: None,
        },
        0,
        0,
        &mut out,
    );
    assert_eq!(
        machine.errors().get(0).unwrap().kind,
        ApiErrorKind::Transport
    );
    let due = machine.next_due_ms().expect("retry");
    machine.tick(due, 0, &mut out);
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 30,
            cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Timeout,
            upload_offset: None,
            upload_url: None,
        },
        due,
        0,
        &mut out,
    );
    assert_eq!(machine.errors().get(1).unwrap().kind, ApiErrorKind::Timeout);
    let due = machine.next_due_ms().expect("retry");
    machine.tick(due, 0, &mut out);
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(30, cancel_gen, 99), due, 0, &mut out);
    assert_eq!(
        machine.errors().get(2).unwrap().kind,
        ApiErrorKind::Transport
    );
}

#[test]
fn due_retry_waits_for_the_session_gate() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(31), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(31, cancel_gen, 503), 0, 0, &mut out);
    machine.set_session_live(false, 0, &mut out);
    assert_eq!(machine.next_due_ms(), None);
    machine.tick(1_000, 0, &mut out);
    assert!(out.send.is_empty());
    machine.set_session_live(true, 1_000, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn stale_cancel_gen_does_not_mutate_state() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(40), 0, &mut out).unwrap();
    let first = send_gen(&out);
    out.clear();
    machine.on_outcome(http(40, first, 503), 0, 0, &mut out);
    machine.tick(1_000, 0, &mut out);
    let second = send_gen(&out);
    assert_ne!(first, second);
    out.clear();
    machine.on_outcome(http(40, first, 200), 1_000, 0, &mut out);
    assert!(out.finish.is_empty());
    machine.on_outcome(http(40, second, 200), 1_001, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Ok);
}

#[test]
fn non_retryable_http_error_finishes_without_retry() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(41), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(41, cancel_gen, 404), 1, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(machine.health(), ApiHealth::Available);
    machine.tick(10_000, 0, &mut out);
    assert!(out.send.is_empty());
}

#[test]
fn cancel_waiting_retrying_and_inflight() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine.submit(session(50), 0, &mut out).unwrap();
    machine.cancel(50, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);
    assert!(out.abort.is_empty());

    ready(&mut machine);
    out.clear();
    machine.submit(anonymous(51), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    machine.cancel(51, &mut out);
    assert_eq!(out.abort[0].req_id, 51);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);

    out.clear();
    machine.submit(anonymous(52), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(52, cancel_gen, 503), 0, 0, &mut out);
    machine.cancel(52, &mut out);
    assert!(out.abort.is_empty());
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);
}

#[test]
fn offline_inflight_emits_abort() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(53), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.set_online(false, 1, &mut out);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert_eq!(out.finish[0].kind, FinishKind::Offline);
    assert_eq!(machine.next_due_ms(), None);
}
