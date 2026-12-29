use yomi_id::{EncodeLease, EntityKey, EntityKind, LocalId, LocalPayload};
use yomi_net::{
    ApiHealth, FinishKind, HostOutcome, HostResult, HttpCall, HttpMethod, HttpRequestEffect,
    NetMachine, NetOut, RequestBody, RequestScope,
};
use yomi_outbox::OutboxWorker;

use yomi_storage::StoragePort;

use crate::outbox_mem::MemOutbox;
use crate::{Answer, ClockPort, NetFault, NetPort, RngPort, Sim};

fn session_call(req_id: u64, body: Vec<u8>) -> HttpCall {
    HttpCall {
        req_id,
        method: HttpMethod::Post,
        url: "/v1/send".into(),
        headers: Default::default(),
        body: RequestBody::Bytes(body),
        timeout_ms: 0,
        scope: RequestScope::Session,
    }
}

fn ready(machine: &mut NetMachine, sim: &Sim) {
    let mut out = NetOut::new();
    machine.set_online(true, sim.clock(), &mut out);
    machine.set_api_base(Some("https://api.example".into()), sim.clock(), &mut out);
    machine.set_session_live(true, sim.clock(), &mut out);
}

fn drive_send(sim: &mut Sim, effect: &HttpRequestEffect) -> crate::ReqId {
    sim.submit(effect.req_id).unwrap()
}

fn outcome_from_delivery(effect: &HttpRequestEffect, answer: Answer, body: Vec<u8>) -> HostOutcome {
    let result = match answer {
        Answer::Retry429(_) => HostResult::Http {
            status: 429,
            body: Vec::new(),
        },
        Answer::Body(_) => HostResult::Http { status: 200, body },
    };
    HostOutcome {
        req_id: effect.req_id,
        cancel_gen: effect.cancel_gen,
        result,
    }
}

#[test]
fn sim_offline_fast_fail() {
    let sim = Sim::new(21);
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine
        .submit(session_call(1, Vec::new()), &mut out)
        .unwrap();
    assert_eq!(out.finish[0].kind, FinishKind::Offline);
    assert!(machine.errors().is_empty());
    assert_eq!(sim.clock(), 0);
}

#[test]
fn sim_five_retryable_failures_trip_health() {
    let mut sim = Sim::new(22);
    let mut machine = NetMachine::default();
    ready(&mut machine, &sim);
    let mut out = NetOut::new();
    for req in 1..=5 {
        machine
            .submit(session_call(req, Vec::new()), &mut out)
            .unwrap();
        let effect = out.send[0].clone();
        let host = drive_send(&mut sim, &effect);
        sim.inject(host, NetFault::Retry429(1)).unwrap();
        let delivered = sim.drain().unwrap();
        assert_eq!(delivered[0].answer, Answer::Retry429(1));
        out.clear();
        let jitter = sim.draw().unwrap();
        machine.on_outcome(
            outcome_from_delivery(&effect, delivered[0].answer, Vec::new()),
            sim.clock(),
            jitter,
            &mut out,
        );
        machine.cancel(req, &mut out);
        out.clear();
        sim.advance(1).unwrap();
    }
    assert_eq!(machine.health(), ApiHealth::Unavailable);
}

#[test]
fn sim_ring_overwrites_after_fifty_retryable_faults() {
    let mut sim = Sim::new(23);
    let mut machine = NetMachine::default();
    ready(&mut machine, &sim);
    let mut out = NetOut::new();
    for req in 1..=51 {
        machine
            .submit(session_call(req, Vec::new()), &mut out)
            .unwrap();
        let effect = out.send[0].clone();
        let host = drive_send(&mut sim, &effect);
        sim.inject(host, NetFault::Retry429(1)).unwrap();
        let delivered = sim.drain().unwrap();
        out.clear();
        machine.on_outcome(
            outcome_from_delivery(&effect, delivered[0].answer, Vec::new()),
            sim.clock(),
            sim.draw().unwrap(),
            &mut out,
        );
        machine.cancel(req, &mut out);
        out.clear();
    }
    assert_eq!(machine.errors().len(), 50);
    assert_eq!(machine.errors().get(0).unwrap().req_id, 2);
    assert_eq!(machine.errors().get(49).unwrap().req_id, 51);
}

#[test]
fn sim_drop_duplicate_and_reorder_feed_host_outcomes() {
    let mut sim = Sim::new(24);
    let mut machine = NetMachine::default();
    ready(&mut machine, &sim);
    let mut out = NetOut::new();

    machine
        .submit(session_call(1, Vec::new()), &mut out)
        .unwrap();
    let first = out.send[0].clone();
    let host = drive_send(&mut sim, &first);
    sim.inject(host, NetFault::Drop).unwrap();
    assert!(sim.drain().unwrap().is_empty());
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 1,
            cancel_gen: first.cancel_gen,
            result: HostResult::Timeout,
        },
        sim.clock(),
        sim.draw().unwrap(),
        &mut out,
    );
    assert!(machine.next_due_ms().is_some());
    machine.cancel(1, &mut out);
    out.clear();

    machine
        .submit(session_call(2, Vec::new()), &mut out)
        .unwrap();
    let second = out.send[0].clone();
    let host = drive_send(&mut sim, &second);
    sim.inject(host, NetFault::Duplicate).unwrap();
    let delivered = sim.drain().unwrap();
    assert_eq!(delivered.len(), 2);
    out.clear();
    machine.on_outcome(
        outcome_from_delivery(&second, delivered[0].answer, b"ok".to_vec()),
        sim.clock(),
        0,
        &mut out,
    );
    machine.on_outcome(
        outcome_from_delivery(&second, delivered[1].answer, b"ok".to_vec()),
        sim.clock(),
        0,
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Ok);
    out.clear();

    machine
        .submit(session_call(3, Vec::new()), &mut out)
        .unwrap();
    machine
        .submit(session_call(4, Vec::new()), &mut out)
        .unwrap();
    let third = out.send[0].clone();
    let fourth = out.send[1].clone();
    let host_a = drive_send(&mut sim, &third);
    let host_b = drive_send(&mut sim, &fourth);
    sim.inject(host_a, NetFault::Reorder).unwrap();
    let delivered = sim.drain().unwrap();
    assert_eq!(delivered[0].req, host_a);
    assert_eq!(delivered[1].req, host_b);
}

#[test]
fn sim_codec_edge_round_trip_through_wire_bytes() {
    let mut sim = Sim::new(25);
    let mut store = MemOutbox::default();
    let local = 9;
    let key = EntityKey {
        kind: EntityKind(1),
        local_raw: local,
    };
    let payload = LocalPayload::encode(1, key, &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key, 1, &payload, sim.clock()))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let wire = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, sim.clock(), |cx| {
        let claimed = cx
            .with_worker(|worker, tx| worker.claim_next(tx, sim.clock(), true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        assert_eq!(claimed.0.seq_id(), seq);
        cx.encode_claimed::<yomi_id::IntAckCodec>(seq, claimed.2, &())
    })
    .unwrap();
    let EncodeLease::Ready(wire) = wire else {
        panic!("codec edge encodes wire bytes");
    };
    assert_eq!(wire, LocalId::<()>::from_raw(local).to_req_id().as_str());

    let mut machine = NetMachine::default();
    ready(&mut machine, &sim);
    let mut out = NetOut::new();
    machine
        .submit(session_call(seq, wire.into_bytes()), &mut out)
        .unwrap();
    assert_eq!(
        out.send[0].body,
        RequestBody::Bytes(
            LocalId::<()>::from_raw(local)
                .to_req_id()
                .as_str()
                .as_bytes()
                .to_vec()
        )
    );
    let effect = out.send[0].clone();
    let host = drive_send(&mut sim, &effect);
    let delivered = sim.drain().unwrap();
    assert_eq!(delivered[0].req, host);
    assert_eq!(delivered[0].answer, Answer::Body(seq));
    out.clear();
    let ack = 42i64.to_le_bytes().to_vec();
    machine.on_outcome(
        outcome_from_delivery(&effect, delivered[0].answer, ack.clone()),
        sim.clock(),
        sim.draw().unwrap(),
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Ok);
    assert_eq!(out.finish[0].body, ack);

    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, sim.clock(), |cx| {
        cx.decode::<yomi_id::IntAckCodec>(&out.finish[0].body)
    })
    .unwrap();
}
