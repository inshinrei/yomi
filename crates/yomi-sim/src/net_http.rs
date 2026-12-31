use yomi_id::{EncodeLease, EntityKey, EntityKind, LocalPayload};
use yomi_net::{
    ApiHealth, FinishKind, HostOutcome, HostResult, HttpCall, HttpMethod, HttpRequestEffect,
    NetMachine, NetOut, RequestBody, RetryLimit, Target,
};
use yomi_outbox::OutboxWorker;
use yomi_storage::StoragePort;

use crate::outbox_mem::MemOutbox;
use crate::{Answer, ClockPort, Delivery, NetFault, NetPort, ReqId, RngPort, Sim};

struct Host {
    sim: Sim,
    machine: NetMachine,
    sent: Vec<(ReqId, HttpRequestEffect)>,
    out: NetOut,
}

impl Host {
    fn ready(seed: u64) -> Self {
        let sim = Sim::new(seed);
        let mut machine = NetMachine::default();
        let mut out = NetOut::new();
        machine.set_online(true, sim.clock(), &mut out);
        machine.set_api_base(Some("https://api.example".into()), sim.clock(), &mut out);
        machine.set_session_live(true, sim.clock(), &mut out);
        Self {
            sim,
            machine,
            sent: Vec::new(),
            out,
        }
    }

    fn submit(&mut self, req_id: u64, method: HttpMethod, retry: RetryLimit, body: Vec<u8>) {
        self.machine
            .submit(
                HttpCall {
                    req_id,
                    method,
                    target: Target::Session("/v1/send".into()),
                    headers: Default::default(),
                    body: RequestBody::Bytes(body),
                    timeout_ms: 0,
                    retry,
                    dedupe: None,
                    endpoint: None,
                },
                self.sim.clock(),
                &mut self.out,
            )
            .unwrap();
        self.flush_sends();
    }

    fn flush_sends(&mut self) {
        for effect in self.out.send.drain(..) {
            let req = self.sim.submit(effect.req_id).unwrap();
            self.sent.push((req, effect));
        }
    }

    fn inject(&mut self, req_id: u64, fault: NetFault) {
        let req = self
            .sent
            .iter()
            .rev()
            .find(|(_, effect)| effect.req_id == req_id)
            .map(|(req, _)| *req)
            .expect("sent");
        self.sim.inject(req, fault).unwrap();
    }

    fn feed(&mut self) {
        let delivered = self.sim.drain().unwrap();
        for delivery in delivered {
            self.deliver(delivery, Vec::new());
        }
        self.flush_sends();
    }

    fn deliver(&mut self, delivery: Delivery, body: Vec<u8>) {
        let Some((_, effect)) = self.sent.iter().find(|(req, _)| *req == delivery.req) else {
            return;
        };
        let result = match delivery.answer {
            Answer::Retry429(_) => HostResult::Http {
                status: 429,
                body: Vec::new(),
                etag: None,
            },
            Answer::Body(_) => HostResult::Http {
                status: 200,
                body,
                etag: None,
            },
        };
        let outcome = HostOutcome {
            req_id: effect.req_id,
            cancel_gen: effect.cancel_gen,
            retry_after_ms: None,
            auth: yomi_net::AuthClass::NotAuth,
            result,
            upload_offset: None,
            upload_url: None,
        };
        let jitter = self.sim.draw().unwrap();
        self.machine
            .on_outcome(outcome, self.sim.clock(), jitter, &mut self.out);
    }
}

#[test]
fn sim_offline_aborts_inflight_and_ignores_late_delivery() {
    let mut host = Host::ready(21);
    host.submit(1, HttpMethod::Post, RetryLimit::ExtraTries(0), Vec::new());
    let effect = host.sent[0].1.clone();
    host.out.clear();
    host.machine
        .set_online(false, host.sim.clock(), &mut host.out);
    assert_eq!(host.out.abort[0].req_id, 1);
    assert_eq!(host.out.abort[0].cancel_gen, effect.cancel_gen);
    assert_eq!(host.out.finish[0].kind, FinishKind::Offline);
    host.feed();
    assert_eq!(host.out.finish.len(), 1);
}

#[test]
fn sim_five_retryable_failures_trip_health() {
    let mut host = Host::ready(22);
    for req in 1..=5 {
        host.submit(req, HttpMethod::Post, RetryLimit::ExtraTries(0), Vec::new());
        host.inject(req, NetFault::Retry429(1));
        host.out.clear();
        host.feed();
        host.out.clear();
        host.sim.advance(1).unwrap();
    }
    assert_eq!(host.machine.health(), ApiHealth::Unavailable);
}

#[test]
fn sim_ring_overwrites_after_fifty_retryable_faults() {
    let mut host = Host::ready(23);
    for req in 1..=51 {
        host.submit(req, HttpMethod::Post, RetryLimit::ExtraTries(0), Vec::new());
        host.inject(req, NetFault::Retry429(1));
        host.out.clear();
        host.feed();
        host.out.clear();
    }
    assert_eq!(host.machine.errors().len(), 50);
    assert_eq!(host.machine.errors().get(0).unwrap().req_id, 2);
    assert_eq!(host.machine.errors().get(49).unwrap().req_id, 51);
}

#[test]
fn sim_duplicate_delivery_finishes_once() {
    let mut host = Host::ready(24);
    host.submit(2, HttpMethod::Post, RetryLimit::ExtraTries(0), Vec::new());
    host.inject(2, NetFault::Duplicate);
    host.out.clear();
    host.feed();
    assert_eq!(host.out.finish.len(), 1);
    assert_eq!(host.out.finish[0].kind, FinishKind::Ok);
}

#[test]
fn sim_reorder_feeds_both_deliveries() {
    let mut host = Host::ready(25);
    host.submit(3, HttpMethod::Post, RetryLimit::ExtraTries(0), Vec::new());
    host.submit(4, HttpMethod::Post, RetryLimit::ExtraTries(0), Vec::new());
    host.inject(4, NetFault::Reorder);
    host.out.clear();
    host.feed();
    assert_eq!(host.out.finish.len(), 2);
    assert_eq!(host.out.finish[0].req_id, 4);
    assert_eq!(host.out.finish[1].req_id, 3);
    assert_eq!(host.out.finish[0].kind, FinishKind::Ok);
    assert_eq!(host.out.finish[1].kind, FinishKind::Ok);
}

#[test]
fn sim_retry_advances_to_next_due_and_succeeds() {
    let mut host = Host::ready(26);
    host.submit(5, HttpMethod::Get, RetryLimit::MethodDefault, Vec::new());
    host.inject(5, NetFault::Retry429(1));
    host.out.clear();
    host.feed();
    let due = host.machine.next_due_ms().expect("retry");
    let wait = due.saturating_sub(host.sim.clock());
    host.sim.advance(wait).unwrap();
    let jitter = host.sim.draw().unwrap();
    host.machine.tick(host.sim.clock(), jitter, &mut host.out);
    host.flush_sends();
    host.feed();
    assert_eq!(host.out.finish[0].req_id, 5);
    assert_eq!(host.out.finish[0].kind, FinishKind::Ok);
}

#[test]
fn sim_codec_edge_round_trip_binds_remote() {
    let mut host = Host::ready(27);
    let mut store = MemOutbox::default();
    let local = 9;
    let key = EntityKey {
        kind: EntityKind(1),
        local_raw: local,
    };
    let payload = LocalPayload::encode(1, key, &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key, 1, &payload, host.sim.clock()))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let wire =
        yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, host.sim.clock(), |cx| {
            let claimed = cx
                .with_worker(|worker, tx| worker.claim_next(tx, host.sim.clock(), true))
                .map_err(yomi_storage::map_err)?
                .ok_or(yomi_id::PersistError::Constraint)?;
            assert_eq!(claimed.0.seq_id(), seq);
            cx.encode_claimed::<yomi_id::IntAckCodec>(seq, claimed.2, &())
        })
        .unwrap();
    let EncodeLease::Ready(wire) = wire else {
        panic!("codec edge encodes wire bytes");
    };
    host.submit(
        seq,
        HttpMethod::Post,
        RetryLimit::ExtraTries(0),
        wire.into_bytes(),
    );
    host.out.clear();
    let delivered = host.sim.drain().unwrap();
    host.deliver(delivered[0], 42i64.to_le_bytes().to_vec());
    assert_eq!(host.out.finish[0].kind, FinishKind::Ok);
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, host.sim.clock(), |cx| {
        cx.decode::<yomi_id::IntAckCodec>(&host.out.finish[0].body)
    })
    .unwrap();
    assert!(
        store
            .ids
            .iter()
            .any(|row| row.remote_int == 42 && row.kind == 1)
    );
}
