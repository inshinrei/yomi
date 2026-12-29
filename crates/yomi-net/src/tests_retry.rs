use crate::tests_support::{call, http, ready, send_gen};
use crate::{
    ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HostResult, NetMachine, NetOut, RequestScope,
};

#[test]
fn retry_is_not_sent_one_millisecond_early() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine
        .submit(call(11, RequestScope::Anonymous), &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(11, cancel_gen, 503), 0, 0, &mut out);
    assert_eq!(machine.next_due_ms(), Some(1_000));
    machine.tick(999, &mut out);
    assert!(out.send.is_empty());
    machine.tick(1_000, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn jitter_never_makes_the_retry_immediate() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine
        .submit(call(12, RequestScope::Anonymous), &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(12, cancel_gen, 503), 0, u64::MAX, &mut out);
    let due = machine.next_due_ms().expect("retry");
    assert!(due >= 750);
    machine.tick(due - 1, &mut out);
    assert!(out.send.is_empty());
}

#[test]
fn three_extra_tries_then_finish_with_the_last_cause() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine
        .submit(call(13, RequestScope::Anonymous), &mut out)
        .unwrap();
    let mut now = 0u64;
    for attempt in 0..4 {
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(13, cancel_gen, 503), now, 0, &mut out);
        if attempt < 3 {
            assert!(out.finish.is_empty());
            now = machine.next_due_ms().expect("retry");
            machine.tick(now, &mut out);
            assert_eq!(out.send.len(), 1);
        }
    }
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(out.finish[0].status, 503);
    assert_eq!(machine.health(), ApiHealth::Available);
}

#[test]
fn five_retryable_attempts_trip_health_and_success_recovers() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut now = 0u64;
    for req in 20..25 {
        machine
            .submit(call(req, RequestScope::Anonymous), &mut out)
            .unwrap();
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(req, cancel_gen, 503), now, 0, &mut out);
        now = now.saturating_add(1);
    }
    assert_eq!(machine.health(), ApiHealth::Unavailable);
    machine
        .submit(call(25, RequestScope::Anonymous), &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(25, cancel_gen, 200), now, 0, &mut out);
    assert_eq!(machine.health(), ApiHealth::Available);
}

#[test]
fn transport_timeout_and_invalid_status_are_retryable() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine
        .submit(call(30, RequestScope::Anonymous), &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 30,
            cancel_gen,
            result: HostResult::Transport,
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
    machine.tick(due, &mut out);
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 30,
            cancel_gen,
            result: HostResult::Timeout,
        },
        due,
        0,
        &mut out,
    );
    assert_eq!(machine.errors().get(1).unwrap().kind, ApiErrorKind::Timeout);
    let due = machine.next_due_ms().expect("retry");
    machine.tick(due, &mut out);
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
    machine
        .submit(call(31, RequestScope::Session), &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(31, cancel_gen, 503), 0, 0, &mut out);
    machine.set_session_live(false, 0, &mut out);
    machine.tick(1_000, &mut out);
    assert!(out.send.is_empty());
    machine.set_session_live(true, 1_000, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn stale_cancel_gen_does_not_mutate_state() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine
        .submit(call(40, RequestScope::Anonymous), &mut out)
        .unwrap();
    let first = send_gen(&out);
    out.clear();
    machine.on_outcome(http(40, first, 503), 0, 0, &mut out);
    machine.tick(1_000, &mut out);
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
    machine
        .submit(call(41, RequestScope::Anonymous), &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(41, cancel_gen, 404), 1, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(machine.health(), ApiHealth::Available);
    machine.tick(10_000, &mut out);
    assert!(out.send.is_empty());
}

#[test]
fn cancel_waiting_retrying_and_inflight() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine
        .submit(call(50, RequestScope::Session), &mut out)
        .unwrap();
    machine.cancel(50, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);
    assert!(out.abort.is_empty());

    ready(&mut machine);
    out.clear();
    machine
        .submit(call(51, RequestScope::Anonymous), &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    machine.cancel(51, &mut out);
    assert_eq!(out.abort[0].req_id, 51);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);

    out.clear();
    machine
        .submit(call(52, RequestScope::Anonymous), &mut out)
        .unwrap();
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
    machine
        .submit(call(53, RequestScope::Anonymous), &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.set_online(false, 1, &mut out);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert_eq!(out.finish[0].kind, FinishKind::Offline);
}
