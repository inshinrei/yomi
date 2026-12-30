use alloc::vec::Vec;

use crate::tests_support::{anonymous, ready, session};
use crate::{FinishKind, NetError, NetMachine, NetOut, RetryConfig};

#[test]
fn offline_submit_fails_fast_and_skips_the_ring() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.submit(session(1), 0, &mut out).unwrap();
    assert!(out.send.is_empty());
    assert_eq!(out.finish[0].kind, FinishKind::Offline);
    assert!(machine.errors().is_empty());
}

#[test]
fn waiting_session_call_fails_when_connectivity_drops() {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine.submit(session(2), 0, &mut out).unwrap();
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
    machine.submit(session(3), 0, &mut out).unwrap();
    machine.set_api_base(Some("https://api.example".into()), 1, &mut out);
    assert!(out.send.is_empty());
    machine.set_api_base(None, 1, &mut out);
    machine.set_session_live(true, 1, &mut out);
    assert!(out.send.is_empty());
    machine.set_api_base(Some("".into()), 1, &mut out);
    assert!(out.send.is_empty());
    machine.set_api_base(Some("https://api.example".into()), 1, &mut out);
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].url.as_str(), "https://api.example/v1/ping");
}

#[test]
fn recovery_flight_parks_session_calls_only() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(session(4), 0, &mut out).unwrap();
    let send = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        crate::HostOutcome {
            req_id: 4,
            cancel_gen: send.cancel_gen,
            session_gen: send.session_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::RefreshCredentials,
            result: crate::HostResult::Http {
                status: 401,
                body: Vec::new(),
                etag: None,
            },
        },
        0,
        0,
        &mut out,
    );
    assert!(out.recover.is_some());
    machine.submit(session(40), 0, &mut out).unwrap();
    machine.submit(anonymous(5), 0, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].url.as_str(), "https://cdn.example/asset");
    let recover = out.recover.expect("recover");
    out.clear();
    machine.on_recover(
        crate::RecoverResult {
            recover_id: recover.recover_id,
            session_gen: recover.session_gen,
            ok: true,
        },
        1,
        &mut out,
    );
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
    machine.submit(session(6), 0, &mut out).unwrap();
    assert_eq!(machine.submit(session(7), 0, &mut out), Err(NetError::Full));
    machine.cancel(6, &mut out);

    ready(&mut machine);
    out.clear();
    machine.submit(anonymous(8), 0, &mut out).unwrap();
    assert_eq!(
        machine.submit(anonymous(9), 0, &mut out),
        Err(NetError::Full)
    );
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(
        crate::tests_support::http(8, cancel_gen, 503),
        0,
        0,
        &mut out,
    );
    assert_eq!(
        machine.submit(anonymous(10), 0, &mut out),
        Err(NetError::Full)
    );
}

#[test]
fn duplicate_req_id_is_rejected() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(11), 0, &mut out).unwrap();
    assert_eq!(
        machine.submit(anonymous(11), 0, &mut out),
        Err(NetError::Duplicate)
    );
}

#[test]
fn paused_machine_parks_until_resume() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.set_paused(true, 0, &mut out);
    machine.submit(anonymous(12), 0, &mut out).unwrap();
    assert!(out.send.is_empty());
    machine.set_paused(false, 2, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn new_clamps_timeout_and_hold_cap() {
    let mut machine = NetMachine::new(RetryConfig {
        timeout_ms: 0,
        hold_cap: 0,
        ..RetryConfig::DEFAULT
    });
    ready(&mut machine);
    let mut out = NetOut::new();
    machine.submit(anonymous(13), 0, &mut out).unwrap();
    assert_eq!(out.send[0].timeout_ms, 1);
    assert_eq!(
        machine.submit(anonymous(14), 0, &mut out),
        Err(NetError::Full)
    );
}
