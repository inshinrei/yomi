#![cfg(test)]

use yomi_id::{EntityKey, EntityKind};
use yomi_net::{InterestConfig, InterestOut, InterestSet, InterestTtl};

use crate::{Answer, ClockPort, NetPort, ReqId, Sim};

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(9),
        local_raw: local,
    }
}

struct Host {
    sim: Sim,
    set: InterestSet,
    sent: Vec<(ReqId, yomi_net::InterestBatch)>,
    out: InterestOut,
}

impl Host {
    fn ready(seed: u64) -> Self {
        let sim = Sim::new(seed);
        let mut set = InterestSet::new(InterestConfig::DEFAULT);
        set.declare_kind(1, InterestTtl::Renew { ttl_ms: 1_000 })
            .unwrap();
        let mut out = InterestOut::new();
        set.set_session_live(true, sim.clock(), &mut out);
        set.set_online(true, sim.clock(), &mut out);
        let mut host = Self {
            sim,
            set,
            sent: Vec::new(),
            out,
        };
        host.set
            .set_view(1, &[key(1), key(2)], host.sim.clock(), &mut host.out)
            .unwrap();
        host.flush();
        host
    }

    fn flush(&mut self) {
        for batch in self.out.subscribe.drain(..) {
            let req = self.sim.submit(batch.req_id).unwrap();
            self.sent.push((req, batch));
        }
    }

    fn deliver_ok(&mut self) {
        let delivered = self.sim.drain().unwrap();
        for delivery in delivered {
            let Some((_, batch)) = self.sent.iter().find(|(req, _)| *req == delivery.req) else {
                continue;
            };
            let ok = matches!(delivery.answer, Answer::Body(_));
            self.set.on_reply(
                batch.req_id,
                batch.cancel_gen,
                ok,
                self.sim.clock(),
                &mut self.out,
            );
        }
        self.flush();
    }
}

#[test]
fn sim_unsubscribing_viewport_keys_stops_ttl_renewal() {
    let mut host = Host::ready(41);
    assert_eq!(host.sent[0].1.keys, vec![key(1), key(2)]);
    host.out.clear();
    host.deliver_ok();
    host.set
        .set_view(1, &[key(1)], host.sim.clock(), &mut host.out)
        .unwrap();
    host.flush();
    assert_eq!(host.sent.len(), 1);
    let due = host.set.next_due_ms().expect("renew");
    host.sim
        .advance(due.saturating_sub(host.sim.clock()))
        .unwrap();
    host.set.tick(host.sim.clock(), &mut host.out);
    host.flush();
    assert_eq!(host.sent.len(), 2);
    assert_eq!(host.sent[1].1.keys, vec![key(1)]);
}
