use yomi_core::NetEffect;

use crate::tests_support::{call, finishes, ready, send_gen, sends};
use crate::{
    ApiHealth, FinishKind, NetError, NetMachine, RequestScope, RetryConfig, decode_finish_prefix,
    finish_event,
};

#[test]
fn offline_submit_fails_fast() {
    let mut machine = NetMachine::with_defaults();
    let mut out = Vec::new();
    machine
        .submit(call(1, RequestScope::Session), 10, &mut out)
        .unwrap();
    assert_eq!(sends(&out), 0);
    assert_eq!(finishes(&out)[0].kind, FinishKind::Offline);
    assert_eq!(machine.waiting_len(), 0);
    assert_eq!(machine.errors().len(), 1);
}

#[test]
fn waiting_session_call_fails_when_connectivity_drops() {
    let mut machine = NetMachine::with_defaults();
    let mut out = Vec::new();
    machine.set_online(true, 0, &mut out);
    machine
        .submit(call(2, RequestScope::Session), 1, &mut out)
        .unwrap();
    assert_eq!(machine.waiting_len(), 1);
    assert!(out.is_empty());
    machine.set_online(false, 2, &mut out);
    assert_eq!(machine.waiting_len(), 0);
    assert_eq!(finishes(&out)[0].kind, FinishKind::Offline);
}

#[test]
fn session_call_waits_for_url_and_live_session_never_for_connectivity() {
    let mut machine = NetMachine::with_defaults();
    let mut out = Vec::new();
    machine.set_online(true, 0, &mut out);
    machine
        .submit(call(3, RequestScope::Session), 1, &mut out)
        .unwrap();
    assert_eq!(machine.waiting_len(), 1);
    machine.set_api_url_ready(true, &mut out);
    assert_eq!(machine.waiting_len(), 1);
    machine.set_session_live(true, &mut out);
    assert_eq!(machine.waiting_len(), 0);
    assert_eq!(sends(&out), 1);
}

#[test]
fn recovery_flight_parks_session_calls_only() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    machine.set_recovery_in_flight(true, &mut out);
    machine
        .submit(call(4, RequestScope::Session), 1, &mut out)
        .unwrap();
    machine
        .submit(call(5, RequestScope::Anonymous), 1, &mut out)
        .unwrap();
    assert_eq!(machine.waiting_len(), 1);
    assert_eq!(sends(&out), 1);
    machine.set_recovery_in_flight(false, &mut out);
    assert_eq!(sends(&out), 2);
}

#[test]
fn wait_queue_backpressures_at_the_cap() {
    let mut machine = NetMachine::new(RetryConfig {
        wait_cap: 1,
        ..RetryConfig::DEFAULT
    });
    let mut out = Vec::new();
    machine.set_online(true, 0, &mut out);
    machine
        .submit(call(6, RequestScope::Session), 1, &mut out)
        .unwrap();
    assert_eq!(
        machine.submit(call(7, RequestScope::Session), 1, &mut out),
        Err(NetError::WaitFull)
    );
    assert_eq!(machine.waiting_len(), 1);
}

#[test]
fn core_ticket_round_trips_to_net_result() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    machine
        .submit_core(
            NetEffect {
                req_id: 8,
                body: b"ping".to_vec(),
            },
            crate::tests_support::route(RequestScope::Anonymous),
            1,
            &mut out,
        )
        .unwrap();
    let cancel_gen = send_gen(&out);
    out.clear();
    machine.on_outcome(
        crate::tests_support::http(8, cancel_gen, 200),
        2,
        0,
        &mut out,
    );
    let finish = finishes(&out)[0].clone();
    let event = finish_event(finish);
    match event {
        yomi_core::Event::NetResult { req_id, outcome } => {
            assert_eq!(req_id, 8);
            let (status, kind, body) = decode_finish_prefix(outcome.as_slice()).unwrap();
            assert_eq!(status, 200);
            assert_eq!(kind, FinishKind::Ok);
            assert!(body.is_empty());
        }
        _ => panic!("expected NetResult"),
    }
    assert_eq!(machine.health(), ApiHealth::Available);
}

#[test]
fn paused_machine_parks_until_resume() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut out = Vec::new();
    machine.set_paused(true, 0, &mut out);
    machine
        .submit(call(9, RequestScope::Anonymous), 1, &mut out)
        .unwrap();
    assert_eq!(machine.waiting_len(), 1);
    machine.set_paused(false, 2, &mut out);
    assert_eq!(sends(&out), 1);
}

#[test]
fn config_clamps_out_of_range_values() {
    let cfg = RetryConfig {
        extra_tries: 99,
        base_delay_ms: 0,
        max_delay_ms: 0,
        health_trip: 0,
        timeout_ms: 0,
        wait_cap: 0,
        inflight_cap: 0,
    }
    .clamped();
    assert_eq!(cfg.extra_tries, 8);
    assert_eq!(cfg.base_delay_ms, 1);
    assert_eq!(cfg.max_delay_ms, 1);
    assert_eq!(cfg.health_trip, 1);
    assert_eq!(cfg.timeout_ms, 1);
    assert_eq!(cfg.wait_cap, 1);
    assert_eq!(cfg.inflight_cap, 1);
}
