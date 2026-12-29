use crate::tests_support::{call, finishes, http, ready, send_gen, sends};
use crate::{
    ApiErrorKind, ApiHealth, FinishKind, HostOutcome, NetMachine, RequestScope, RetryConfig,
    retry_delay_ms, retryable_status,
};

#[test]
fn default_retry_delays_double_from_1s_to_8s_minus_jitter() {
    let cfg = RetryConfig::DEFAULT;
    assert_eq!(retry_delay_ms(cfg, 0, 0), 1_000);
    assert_eq!(retry_delay_ms(cfg, 1, 0), 2_000);
    assert_eq!(retry_delay_ms(cfg, 2, 0), 4_000);
    assert_eq!(retry_delay_ms(cfg, 3, 0), 8_000);
    assert_eq!(retry_delay_ms(cfg, 0, 250), 750);
    assert_eq!(retry_delay_ms(cfg, 2, 9_000), 0);
}

#[test]
fn retryable_statuses_are_5xx_and_429() {
    assert!(retryable_status(429));
    assert!(retryable_status(500));
    assert!(retryable_status(503));
    assert!(!retryable_status(404));
    assert!(!retryable_status(200));
    assert!(!retryable_status(304));
}

#[test]
fn three_extra_tries_then_exhausted() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    machine
        .submit(call(11, RequestScope::Anonymous), 0, &mut out)
        .unwrap();
    let mut now = 0u64;
    for attempt in 0..4 {
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(11, cancel_gen, 503), now, 0, &mut out);
        if attempt < 3 {
            assert!(finishes(&out).is_empty());
            let delay = retry_delay_ms(RetryConfig::DEFAULT, attempt, 0);
            now = now.saturating_add(u64::from(delay));
            machine.tick(now, &mut out);
            assert_eq!(sends(&out), 1);
        }
    }
    assert_eq!(finishes(&out)[0].kind, FinishKind::Exhausted);
    assert_eq!(machine.consecutive_failures(), 4);
    assert_eq!(machine.health(), ApiHealth::Available);
}

#[test]
fn five_retryable_attempts_trip_health_and_success_recovers() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    let mut now = 0u64;
    for req in 20..25 {
        machine
            .submit(call(req, RequestScope::Anonymous), now, &mut out)
            .unwrap();
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(req, cancel_gen, 503), now, 0, &mut out);
        now = now.saturating_add(1);
    }
    assert_eq!(machine.consecutive_failures(), 5);
    assert_eq!(machine.health(), ApiHealth::Unavailable);
    machine
        .submit(call(25, RequestScope::Anonymous), now, &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(25, cancel_gen, 200), now, 0, &mut out);
    assert_eq!(machine.health(), ApiHealth::Available);
    assert_eq!(machine.consecutive_failures(), 0);
}

#[test]
fn transport_and_timeout_are_retryable_attempts() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    machine
        .submit(call(30, RequestScope::Anonymous), 0, &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        HostOutcome::Transport {
            req_id: 30,
            cancel_gen,
            session_gen: 0,
        },
        0,
        0,
        &mut out,
    );
    assert_eq!(machine.consecutive_failures(), 1);
    assert_eq!(
        machine.errors().get(0).unwrap().kind,
        ApiErrorKind::Transport
    );
    machine.tick(1_000, &mut out);
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        HostOutcome::Timeout {
            req_id: 30,
            cancel_gen,
            session_gen: 0,
        },
        1_000,
        0,
        &mut out,
    );
    assert_eq!(machine.consecutive_failures(), 2);
    assert_eq!(machine.errors().get(1).unwrap().kind, ApiErrorKind::Timeout);
}

#[test]
fn stale_cancel_gen_does_not_mutate_state() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    machine
        .submit(call(40, RequestScope::Anonymous), 0, &mut out)
        .unwrap();
    let first = send_gen(&out);
    out.clear();
    machine.on_outcome(http(40, first, 503), 0, 0, &mut out);
    machine.tick(1_000, &mut out);
    let second = send_gen(&out);
    assert_ne!(first, second);
    out.clear();
    machine.on_outcome(http(40, first, 200), 1_000, 0, &mut out);
    assert!(out.is_empty());
    assert_eq!(machine.inflight_len(), 1);
    machine.on_outcome(http(40, second, 200), 1_001, 0, &mut out);
    assert_eq!(finishes(&out)[0].kind, FinishKind::Ok);
}

#[test]
fn stale_session_gen_is_dropped_and_bump_cancels_inflight() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    machine
        .submit(call(50, RequestScope::Anonymous), 0, &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        crate::HostOutcome::Http {
            req_id: 50,
            cancel_gen,
            session_gen: 9,
            status: 200,
            body: Vec::new(),
        },
        1,
        0,
        &mut out,
    );
    assert!(out.is_empty());
    assert_eq!(machine.inflight_len(), 1);
    machine.set_session_gen(1, &mut out);
    assert_eq!(finishes(&out)[0].kind, FinishKind::Cancelled);
    assert_eq!(machine.inflight_len(), 0);
}

#[test]
fn non_retryable_http_error_finishes_without_retry() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    machine
        .submit(call(41, RequestScope::Anonymous), 0, &mut out)
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(41, cancel_gen, 404), 1, 0, &mut out);
    assert_eq!(finishes(&out)[0].kind, FinishKind::Http);
    assert_eq!(machine.health(), ApiHealth::Available);
    machine.tick(10_000, &mut out);
    assert_eq!(sends(&out), 0);
}
