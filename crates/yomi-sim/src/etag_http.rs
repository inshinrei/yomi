#![cfg(test)]

use yomi_net::{
    EtagPollConfig, EtagPoller, HostOutcome, HostResult, NetMachine, NetOut, PollSpec, Target,
};
use yomi_prim::DirtyBitset;

use crate::{Answer, ClockPort, NetPort, ReqId, Sim};

struct Host {
    sim: Sim,
    net: NetMachine,
    poller: EtagPoller,
    net_out: NetOut,
    sent: Vec<(ReqId, yomi_net::HttpRequestEffect)>,
    dirty: DirtyBitset,
    writes: u32,
}

impl Host {
    fn ready(seed: u64) -> Self {
        let sim = Sim::new(seed);
        let mut net = NetMachine::default();
        let mut net_out = NetOut::new();
        net.set_online(true, sim.clock(), &mut net_out);
        net.set_api_base(
            Some("https://api.example".into()),
            sim.clock(),
            &mut net_out,
        );
        net.set_session_live(true, sim.clock(), &mut net_out);
        let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT, 20);
        poller.set_session_live(true, sim.clock(), &mut net, &mut net_out);
        poller.set_online(true, sim.clock(), &mut net, &mut net_out);
        poller
            .add(
                PollSpec {
                    key: 1,
                    interval_ms: 1_000,
                    pause_when_hidden: true,
                    last_etag: None,
                },
                Target::Session("/v1/state".into()),
                sim.clock(),
            )
            .unwrap();
        poller.drive(&mut net, sim.clock(), &mut net_out);
        let mut host = Self {
            sim,
            net,
            poller,
            net_out,
            sent: Vec::new(),
            dirty: DirtyBitset::default(),
            writes: 0,
        };
        host.flush();
        host
    }

    fn flush(&mut self) {
        for effect in self.net_out.send.drain(..) {
            let req = self.sim.submit(effect.req_id).unwrap();
            self.sent.push((req, effect));
        }
    }

    fn deliver(&mut self, status: u16, etag: Option<&str>) {
        let delivered = self.sim.drain().unwrap();
        for delivery in delivered {
            let Some((_, effect)) = self.sent.iter().find(|(req, _)| *req == delivery.req) else {
                continue;
            };
            let result = match delivery.answer {
                Answer::Retry429(_) => HostResult::Http {
                    status: 429,
                    body: Vec::new(),
                    etag: None,
                },
                Answer::Body(_) => HostResult::Http {
                    status,
                    body: if status == 304 {
                        Vec::new()
                    } else {
                        b"row".to_vec()
                    },
                    etag: etag.map(Into::into),
                },
            };
            self.net_out.clear();
            self.net.on_outcome(
                HostOutcome {
                    req_id: effect.req_id,
                    cancel_gen: effect.cancel_gen,
                    retry_after_ms: None,
                    auth: yomi_net::AuthClass::NotAuth,
                    result,
                    upload_offset: None,
                    upload_url: None,
                },
                self.sim.clock(),
                0,
                &mut self.net_out,
            );
            if let Some(finish) = self.net_out.finish.last() {
                let writes = &mut self.writes;
                let dirty = &mut self.dirty;
                self.poller
                    .on_finish(finish, self.sim.clock(), |_, _, _| {
                        *writes = writes.saturating_add(1);
                        dirty.mark(1);
                        Ok::<(), ()>(())
                    })
                    .unwrap();
            }
        }
        self.flush();
    }
}

#[test]
fn sim_hidden_tab_pauses_polls() {
    let mut host = Host::ready(51);
    assert_eq!(host.sent.len(), 1);
    host.net_out.clear();
    host.poller
        .set_visible(false, host.sim.clock(), &mut host.net, &mut host.net_out);
    assert_eq!(host.net_out.abort.len(), 1);
    host.sim.advance(5_000).unwrap();
    host.poller
        .drive(&mut host.net, host.sim.clock(), &mut host.net_out);
    host.flush();
    assert_eq!(host.sent.len(), 1);
}

#[test]
fn sim_http_304_emits_zero_query_deltas() {
    let mut host = Host::ready(52);
    host.deliver(200, Some("\"v1\""));
    assert_eq!(host.writes, 1);
    assert!(host.dirty.intersects(&{
        let mut bits = DirtyBitset::default();
        bits.mark(1);
        bits
    }));
    host.dirty.clear_all();
    let due = host.poller.next_due_ms().expect("due");
    host.sim
        .advance(due.saturating_sub(host.sim.clock()))
        .unwrap();
    host.net_out.clear();
    host.poller
        .drive(&mut host.net, host.sim.clock(), &mut host.net_out);
    host.flush();
    assert!(
        host.sent
            .last()
            .unwrap()
            .1
            .headers
            .iter()
            .any(|(name, _)| name == "If-None-Match")
    );
    host.deliver(304, None);
    assert_eq!(host.writes, 1);
    assert!(!host.dirty.intersects(&{
        let mut bits = DirtyBitset::default();
        bits.mark(1);
        bits
    }));
}
