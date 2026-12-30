use alloc::vec::Vec;

use crate::tests_support::{anonymous, http, ready};
use crate::{
    EndpointId, FinishKind, HostOutcome, HostResult, NetError, NetMachine, NetOut, RetryConfig,
};

fn limited(req_id: u64) -> crate::HttpCall {
    let mut call = anonymous(req_id);
    call.endpoint = Some(EndpointId(1));
    call
}

#[test]
fn zero_capacity_is_rejected() {
    let mut machine = NetMachine::default();
    assert_eq!(
        machine.declare_endpoint(EndpointId(1), 0, 1, 0),
        Err(NetError::Rate)
    );
}

#[test]
fn zero_refill_is_rejected() {
    let mut machine = NetMachine::default();
    assert_eq!(
        machine.declare_endpoint(EndpointId(1), 1, 0, 0),
        Err(NetError::Rate)
    );
}

#[test]
fn unknown_endpoint_is_rejected() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    assert_eq!(
        machine.submit(limited(1), 0, &mut out),
        Err(NetError::UnknownEndpoint)
    );
}

#[test]
fn throttle_waits_inside_the_machine_and_reports_due() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    machine.declare_endpoint(EndpointId(1), 1, 1, 0).unwrap();
    let mut out = NetOut::new();
    machine.submit(limited(2), 0, &mut out).unwrap();
    assert_eq!(out.send.len(), 1);
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(http(2, cancel_gen, 200), 0, 0, &mut out);
    out.clear();
    machine.submit(limited(3), 0, &mut out).unwrap();
    assert!(out.send.is_empty());
    assert_eq!(machine.next_due_ms(), Some(1_000));
    machine.tick(999, 0, &mut out);
    assert!(out.send.is_empty());
    machine.tick(1_000, 0, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn retry_after_blocks_the_endpoint_and_the_retry() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    machine.declare_endpoint(EndpointId(1), 8, 100, 0).unwrap();
    let mut out = NetOut::new();
    machine.submit(limited(4), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 4,
            cancel_gen,
            retry_after_ms: Some(5_000),
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Http {
                status: 429,
                body: Vec::new(),
                etag: None,
            },
        },
        0,
        0,
        &mut out,
    );
    let due = machine.next_due_ms().expect("retry");
    assert!(due >= 5_000);
    machine.tick(due - 1, 0, &mut out);
    assert!(out.send.is_empty());
    machine.submit(limited(5), due - 1, &mut out).unwrap();
    assert!(out.send.is_empty());
}

#[test]
fn offline_finishes_a_throttled_call_immediately() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    machine.declare_endpoint(EndpointId(1), 1, 1, 0).unwrap();
    let mut out = NetOut::new();
    machine.submit(limited(6), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(http(6, cancel_gen, 200), 0, 0, &mut out);
    out.clear();
    machine.submit(limited(7), 0, &mut out).unwrap();
    assert!(out.send.is_empty());
    machine.set_online(false, 1, &mut out);
    assert_eq!(out.finish[0].kind, FinishKind::Offline);
    assert!(machine.next_due_ms().is_none());
}

#[test]
fn retry_takes_another_token() {
    let mut machine = NetMachine::new(RetryConfig {
        base_delay_ms: 1,
        max_delay_ms: 1,
        ..RetryConfig::DEFAULT
    });
    ready(&mut machine);
    machine.declare_endpoint(EndpointId(1), 1, 1, 0).unwrap();
    let mut out = NetOut::new();
    machine.submit(limited(8), 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(http(8, cancel_gen, 503), 0, 0, &mut out);
    let due = machine.next_due_ms().expect("retry");
    machine.tick(due, 0, &mut out);
    assert!(out.send.is_empty());
    let later = machine.next_due_ms().expect("token");
    assert!(later > due);
    machine.tick(later, 0, &mut out);
    assert_eq!(out.send.len(), 1);
}
