use crate::tests_support::{anonymous, http, ready, send_gen, session};
use crate::{
    ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HostResult, HttpMethod, NetMachine, NetOut,
    RequestScope, RetryLimit,
};

fn post(req_id: u64) -> crate::HttpCall {
    let mut call = anonymous(req_id);
    call.method = HttpMethod::Post;
    call
}

fn patch(req_id: u64) -> crate::HttpCall {
    let mut call = anonymous(req_id);
    call.method = HttpMethod::Patch;
    call
}

#[test]
fn post_and_patch_do_not_retry_timeout_or_503_by_default() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();

    machine.submit(post(70), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 70,
            cancel_gen,
            session_gen: crate::SessionGen(0),
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Timeout,
        },
        1,
        0,
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Timeout);
    assert_eq!(machine.errors().get(0).unwrap().kind, ApiErrorKind::Timeout);
    assert!(machine.next_due_ms().is_none());

    machine.submit(patch(71), 2, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(71, cancel_gen, 503), 3, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(out.finish[0].status, 503);
    assert_eq!(machine.errors().len(), 2);
    machine.tick(10_000, 0, &mut out);
    assert!(out.send.is_empty());
}

#[test]
fn extra_tries_zero_finishes_get_on_timeout_and_503() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();

    let mut timeout_call = anonymous(80);
    timeout_call.retry = RetryLimit::ExtraTries(0);
    machine.submit(timeout_call, 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 80,
            cancel_gen,
            session_gen: crate::SessionGen(0),
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Timeout,
        },
        1,
        0,
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Timeout);
    assert_eq!(machine.errors().get(0).unwrap().kind, ApiErrorKind::Timeout);
    assert_eq!(machine.next_due_ms(), None);

    let mut http_call = anonymous(81);
    http_call.retry = RetryLimit::ExtraTries(0);
    machine.submit(http_call, 2, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(81, cancel_gen, 503), 3, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(out.finish[0].status, 503);
    assert_eq!(machine.errors().len(), 2);
    machine.tick(10_000, 0, &mut out);
    assert!(out.send.is_empty());
}

#[test]
fn zero_retry_failures_still_trip_health() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    for req in 82..87 {
        let mut call = anonymous(req);
        call.retry = RetryLimit::ExtraTries(0);
        machine.submit(call, req, &mut out).unwrap();
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(req, cancel_gen, 503), req, 0, &mut out);
        assert_eq!(out.finish[0].kind, FinishKind::Http);
        out.clear();
    }
    assert_eq!(machine.health(), ApiHealth::Unavailable);
    assert_eq!(machine.errors().len(), 5);
}

#[test]
fn post_retries_when_opted_in() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut call = post(72);
    call.retry = RetryLimit::ExtraTries(1);
    machine.submit(call, 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(72, cancel_gen, 503), 0, 0, &mut out);
    assert!(out.finish.is_empty());
    assert_eq!(machine.next_due_ms(), Some(1_000));
    machine.tick(1_000, 0, &mut out);
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(72, cancel_gen, 503), 1_000, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(out.finish[0].status, 503);
    assert_eq!(machine.next_due_ms(), None);
}

#[test]
fn extra_tries_above_config_are_clamped() {
    let mut machine = NetMachine::new(crate::RetryConfig {
        extra_tries: 1,
        ..crate::RetryConfig::DEFAULT
    });
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut call = anonymous(87);
    call.retry = RetryLimit::ExtraTries(8);
    machine.submit(call, 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(87, cancel_gen, 503), 0, 0, &mut out);
    assert!(out.finish.is_empty());
    machine.tick(1_000, 0, &mut out);
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(http(87, cancel_gen, 503), 1_000, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(machine.next_due_ms(), None);
}

#[test]
fn silent_host_times_out_inflight_and_aborts() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut call = anonymous(73);
    call.timeout_ms = 50;
    machine.submit(call, 10, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    assert_eq!(machine.next_due_ms(), Some(60));
    out.clear();
    machine.tick(59, 0, &mut out);
    assert!(out.abort.is_empty() && out.finish.is_empty() && out.send.is_empty());
    machine.tick(60, 0, &mut out);
    assert_eq!(out.abort[0].req_id, 73);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert_eq!(machine.errors().get(0).unwrap().kind, ApiErrorKind::Timeout);
    assert_eq!(machine.next_due_ms(), Some(1_060));
}

#[test]
fn one_tick_expires_two_inflight_calls() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut first = anonymous(76);
    first.timeout_ms = 15;
    first.retry = RetryLimit::ExtraTries(0);
    let mut second = anonymous(77);
    second.timeout_ms = 15;
    second.retry = RetryLimit::ExtraTries(0);
    machine.submit(first, 0, &mut out).unwrap();
    machine.submit(second, 0, &mut out).unwrap();
    out.clear();
    machine.tick(15, 0, &mut out);
    assert_eq!(out.abort.len(), 2);
    assert_eq!(out.abort[0].req_id, 76);
    assert_eq!(out.abort[1].req_id, 77);
    assert_eq!(out.finish.len(), 2);
    assert_eq!(out.finish[0].kind, FinishKind::Timeout);
    assert_eq!(out.finish[1].kind, FinishKind::Timeout);
}

#[test]
fn inflight_deadline_still_fires_while_paused() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut call = post(74);
    call.timeout_ms = 20;
    call.retry = RetryLimit::ExtraTries(0);
    machine.submit(call, 0, &mut out).unwrap();
    machine.set_paused(true, 0, &mut out);
    assert_eq!(machine.next_due_ms(), Some(20));
    out.clear();
    machine.tick(20, 0, &mut out);
    assert_eq!(out.abort[0].req_id, 74);
    assert_eq!(out.finish[0].kind, FinishKind::Timeout);
}

#[test]
fn per_call_timeout_clamps_to_documented_range() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut call = anonymous(75);
    call.timeout_ms = 200_000;
    machine.submit(call, 0, &mut out).unwrap();
    assert_eq!(out.send[0].timeout_ms, 120_000);
    assert_eq!(machine.next_due_ms(), Some(120_000));
}

#[test]
fn reset_session_cancels_waiting_inflight_and_retry_session_calls() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine.submit(session(90), 0, &mut out).unwrap();
    machine.submit(anonymous(91), 0, &mut out).unwrap();
    machine.reset_session(&mut out);
    assert_eq!(out.finish[0].req_id, 90);
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);
    assert!(out.abort.is_empty());
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].req_id, 91);
    let anonymous_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(http(91, anonymous_gen, 200), 1, 0, &mut out);
    assert_eq!(out.finish[0].req_id, 91);
    assert_eq!(out.finish[0].kind, FinishKind::Ok);

    ready(&mut machine);
    out.clear();
    machine.submit(session(92), 0, &mut out).unwrap();
    let inflight = send_gen(&out);
    out.clear();
    machine.reset_session(&mut out);
    assert_eq!(out.abort[0].req_id, 92);
    assert_eq!(out.abort[0].cancel_gen, inflight);
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);
    machine.on_outcome(http(92, inflight, 200), 1, 0, &mut out);
    assert_eq!(out.finish.len(), 1);

    ready(&mut machine);
    out.clear();
    machine.submit(session(93), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    let session_gen = out.send[0].session_gen;
    out.clear();
    let mut retry = http(93, cancel_gen, 503);
    retry.session_gen = session_gen;
    machine.on_outcome(retry, 0, 0, &mut out);
    machine.reset_session(&mut out);
    assert!(out.abort.is_empty());
    assert_eq!(out.finish[0].req_id, 93);
    assert_eq!(out.finish[0].kind, FinishKind::Cancelled);
    machine.set_session_live(true, 1_000, &mut out);
    machine.tick(1_000, 0, &mut out);
    assert!(out.send.is_empty());
}

#[test]
fn session_pause_keeps_held_session_calls() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(94), 0, &mut out).unwrap();
    let cancel_gen = send_gen(&out);
    machine.set_session_live(false, 0, &mut out);
    out.clear();
    machine.on_outcome(http(94, cancel_gen, 200), 1, 0, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Ok);
}

#[test]
fn send_carries_session_or_anonymous_scope() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(95), 0, &mut out).unwrap();
    machine.submit(anonymous(96), 0, &mut out).unwrap();
    assert_eq!(out.send[0].scope, RequestScope::Session);
    assert_eq!(out.send[1].scope, RequestScope::Anonymous);
}
