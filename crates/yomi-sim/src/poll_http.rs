#![cfg(test)]

use yomi_net::{
    HostOutcome, HostResult, HttpRequestEffect, LongPollMachine, PollEvent, PollOut, PollSplit,
};

use crate::{Answer, ClockPort, Delivery, NetPort, ReqId, RngPort, Sim};

struct Host {
    sim: Sim,
    machine: LongPollMachine,
    sent: Vec<(ReqId, HttpRequestEffect)>,
    out: PollOut,
}

impl Host {
    fn ready(seed: u64) -> Self {
        let sim = Sim::new(seed);
        let mut machine = LongPollMachine::default();
        let mut out = PollOut::new();
        machine
            .restore_url("https://poll.example/fetch?cursor=1")
            .unwrap();
        machine.set_session_live(true, sim.clock(), &mut out);
        machine.set_online(true, sim.clock(), &mut out);
        machine.start(sim.clock(), &mut out);
        let mut host = Self {
            sim,
            machine,
            sent: Vec::new(),
            out,
        };
        host.flush_sends();
        host
    }

    fn flush_sends(&mut self) {
        for effect in self.out.send.drain(..) {
            let req = self.sim.submit(effect.req_id).unwrap();
            self.sent.push((req, effect));
        }
    }

    fn last_effect(&self) -> &HttpRequestEffect {
        &self.sent.last().expect("sent").1
    }

    fn deliver_ok(&mut self, body: Vec<u8>) {
        let delivered = self.sim.drain().unwrap();
        self.apply(delivered, body);
        self.flush_sends();
    }

    fn apply(&mut self, delivered: Vec<Delivery>, body: Vec<u8>) {
        for delivery in delivered {
            let Some((_, effect)) = self.sent.iter().find(|(req, _)| *req == delivery.req) else {
                continue;
            };
            let result = match delivery.answer {
                Answer::Retry429(_) => HostResult::Http {
                    status: 429,
                    body: Vec::new(),
                },
                Answer::Body(_) => HostResult::Http {
                    status: 200,
                    body: body.clone(),
                },
            };
            self.machine.on_outcome(
                HostOutcome {
                    req_id: effect.req_id,
                    cancel_gen: effect.cancel_gen,
                    result,
                },
                self.sim.clock(),
                &mut self.out,
            );
        }
    }

    fn timeout_hold(&mut self) {
        let due = self.machine.next_due_ms().expect("hold");
        let wait = due.saturating_sub(self.sim.clock());
        self.sim.advance(wait).unwrap();
        self.sim.draw().unwrap();
        self.out.clear();
        self.machine.tick(self.sim.clock(), &mut self.out);
        self.flush_sends();
    }
}

fn one_event_split(url: &str) -> PollSplit {
    PollSplit {
        next_url: url.into(),
        events: vec![PollEvent {
            wire: 7i64.to_le_bytes().to_vec(),
        }],
        fetch_timeout_ms: 30_000,
        next_delay_ms: 0,
    }
}

#[test]
fn sim_url_rotation_uses_the_next_fetch_base() {
    let mut host = Host::ready(31);
    assert_eq!(
        host.last_effect().url,
        "https://poll.example/fetch?cursor=1"
    );
    host.out.clear();
    host.deliver_ok(b"split".to_vec());
    host.machine.take_body();
    host.machine
        .accept_split(
            one_event_split("https://poll.example/fetch?cursor=2"),
            host.sim.clock(),
        )
        .unwrap();
    let flush = host.machine.begin_flush(host.sim.clock());
    assert_eq!(
        flush.url.as_deref(),
        Some("https://poll.example/fetch?cursor=2")
    );
    host.machine.finish_flush(host.sim.clock(), &mut host.out);
    host.machine.start(host.sim.clock(), &mut host.out);
    host.flush_sends();
    assert_eq!(
        host.last_effect().url,
        "https://poll.example/fetch?cursor=2"
    );
}

#[test]
fn sim_double_timeout_parks_the_loop() {
    let mut host = Host::ready(32);
    host.timeout_hold();
    assert!(!host.machine.parked());
    assert_eq!(host.sent.len(), 2);
    host.timeout_hold();
    assert!(host.machine.parked());
    assert_eq!(host.sent.len(), 2);
}

#[test]
fn sim_offline_pause_and_instant_resume_on_reconnect() {
    let mut host = Host::ready(33);
    let cancel_gen = host.last_effect().cancel_gen;
    host.out.clear();
    host.machine
        .set_online(false, host.sim.clock(), &mut host.out);
    assert_eq!(host.out.abort[0].cancel_gen, cancel_gen);
    host.out.clear();
    host.machine
        .set_online(true, host.sim.clock(), &mut host.out);
    host.flush_sends();
    assert_eq!(host.sent.len(), 2);
    assert_eq!(
        host.last_effect().url,
        "https://poll.example/fetch?cursor=1"
    );
}
