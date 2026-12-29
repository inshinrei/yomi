use crate::tests_support::{call, ready};
use crate::{ApiHealth, FinishKind, NetError, NetMachine, NetOut, RequestScope, RetryConfig};

#[test]
fn offline_submit_fails_fast_and_skips_the_ring() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine
        .submit(call(1, RequestScope::Session), &mut out)
        .unwrap();
    assert!(out.send.is_empty());
    assert_eq!(out.finish[0].kind, FinishKind::Offline);
    assert!(machine.errors().is_empty());
}

#[test]
fn waiting_session_call_fails_when_connectivity_drops() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine
        .submit(call(2, RequestScope::Session), &mut out)
        .unwrap();
    assert!(out.send.is_empty() && out.finish.is_empty());
    machine.set_online(false, 2, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Offline);
    assert!(machine.errors().is_empty());
}

#[test]
fn session_call_waits_for_base_url_and_live_session() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine
        .submit(call(3, RequestScope::Session), &mut out)
        .unwrap();
    machine.set_api_base(Some("https://api.example".into()), 1, &mut out);
    assert!(out.send.is_empty());
    machine.set_session_live(true, 1, &mut out);
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].url.as_str(), "https://api.example/v1/ping");
}

#[test]
fn recovery_flight_parks_session_calls_only() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.set_recovery_in_flight(true, 0, &mut out);
    machine
        .submit(call(4, RequestScope::Session), &mut out)
        .unwrap();
    machine
        .submit(call(5, RequestScope::Anonymous), &mut out)
        .unwrap();
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].url.as_str(), "https://cdn.example/asset");
    machine.set_recovery_in_flight(false, 1, &mut out);
    assert_eq!(out.send.len(), 2);
}

#[test]
fn hold_cap_backpressures_waiting_inflight_and_retrying() {
    let mut machine = NetMachine::new(RetryConfig {
        hold_cap: 1,
        ..RetryConfig::DEFAULT
    });
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine
        .submit(call(6, RequestScope::Session), &mut out)
        .unwrap();
    assert_eq!(
        machine.submit(call(7, RequestScope::Session), &mut out),
        Err(NetError::Full)
    );
}

#[test]
fn paused_machine_parks_until_resume() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.set_paused(true, 0, &mut out);
    machine
        .submit(call(9, RequestScope::Anonymous), &mut out)
        .unwrap();
    assert!(out.send.is_empty());
    machine.set_paused(false, 2, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn config_clamps_out_of_range_values() {
    let cfg = RetryConfig {
        extra_tries: 99,
        base_delay_ms: 0,
        max_delay_ms: 0,
        health_trip: 0,
        timeout_ms: 0,
        hold_cap: 0,
    }
    .clamped();
    assert_eq!(cfg.extra_tries, 8);
    assert_eq!(cfg.base_delay_ms, 1);
    assert_eq!(cfg.max_delay_ms, 1);
    assert_eq!(cfg.health_trip, 1);
    assert_eq!(cfg.timeout_ms, 1);
    assert_eq!(cfg.hold_cap, 1);
}

#[test]
fn health_starts_available() {
    assert_eq!(NetMachine::default().health(), ApiHealth::Available);
}
