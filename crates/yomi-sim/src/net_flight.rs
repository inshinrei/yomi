#![cfg(test)]

use yomi_net::{
    AuthClass, FinishKind, HostOutcome, HostResult, HttpCall, HttpMethod, HttpRequestEffect,
    NetMachine, NetOut, RecoverKind, RecoverResult, RequestBody, RetryLimit, Target,
};

use crate::{Answer, ClockPort, Delivery, NetPort, ReqId, Sim};

/// App codec classifier. `yomi-net` never sees these codes.
fn classify(app_code: Option<u32>) -> AuthClass {
    match app_code {
        Some(40_107) => AuthClass::RefreshCredentials,
        Some(40_100 | 40_200) => AuthClass::RestartSession,
        Some(_) | None => AuthClass::NotAuth,
    }
}

struct Host {
    sim: Sim,
    machine: NetMachine,
    sent: Vec<(ReqId, HttpRequestEffect)>,
    out: NetOut,
    recover_sends: u32,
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
            recover_sends: 0,
        }
    }

    fn submit(&mut self, req_id: u64) {
        self.machine
            .submit(
                HttpCall {
                    req_id,
                    method: HttpMethod::Get,
                    target: Target::Session("/v1/profile".into()),
                    headers: Default::default(),
                    body: RequestBody::Bytes(Vec::new()),
                    timeout_ms: 0,
                    retry: RetryLimit::ExtraTries(0),
                    dedupe: None,
                    endpoint: None,
                },
                self.sim.clock(),
                &mut self.out,
            )
            .unwrap();
        self.flush();
    }

    fn flush(&mut self) {
        for effect in self.out.send.drain(..) {
            let req = self.sim.submit(effect.req_id).unwrap();
            self.sent.push((req, effect));
        }
    }

    fn deliver_http(&mut self, status: u16, app_code: Option<u32>) {
        let delivered = self.sim.drain().unwrap();
        for delivery in delivered {
            let had = self.out.recover.is_some();
            self.reply(delivery, status, app_code);
            if !had && self.out.recover.is_some() {
                self.recover_sends = self.recover_sends.saturating_add(1);
            }
        }
        self.flush();
    }

    fn reply(&mut self, delivery: Delivery, status: u16, app_code: Option<u32>) {
        let Some((_, effect)) = self.sent.iter().find(|(req, _)| *req == delivery.req) else {
            return;
        };
        let status = match delivery.answer {
            Answer::Retry429(_) => 429,
            Answer::Body(_) => status,
        };
        let mut outcome = HostOutcome::plain(
            effect.req_id,
            effect.cancel_gen,
            HostResult::Http {
                status,
                body: Vec::new(),
                etag: None,
            },
        );
        outcome.auth = classify(app_code);
        self.machine
            .on_outcome(outcome, self.sim.clock(), 0, &mut self.out);
    }
}

#[test]
fn sim_twenty_expired_calls_trigger_one_refresh() {
    let mut host = Host::ready(52);
    for req in 1..=20 {
        host.submit(req);
    }
    assert_eq!(host.sent.len(), 20);
    host.deliver_http(401, Some(40_107));
    assert_eq!(host.recover_sends, 1);
    assert_eq!(
        host.out.recover.as_ref().map(|recover| recover.kind),
        Some(RecoverKind::Refresh)
    );
    assert!(host.out.finish.is_empty());
    let recover = host.out.recover.expect("recover");
    host.out.clear();
    host.machine.on_recover(
        RecoverResult {
            recover_id: recover.recover_id,
            ok: true,
        },
        host.sim.clock(),
        &mut host.out,
    );
    host.flush();
    assert_eq!(host.sent.len(), 40);
    host.deliver_http(200, None);
    assert_eq!(host.out.finish.len(), 20);
    assert!(
        host.out
            .finish
            .iter()
            .all(|finish| finish.kind == FinishKind::Ok)
    );
}

#[test]
fn sim_40300_is_a_domain_error_without_logout() {
    let mut host = Host::ready(53);
    host.submit(1);
    host.deliver_http(403, Some(40_300));
    assert_eq!(host.recover_sends, 0);
    assert!(host.out.recover.is_none());
    assert_eq!(host.out.finish[0].kind, FinishKind::Http);
    assert_eq!(host.out.finish[0].status, 403);
    host.out.clear();
    host.submit(2);
    assert_eq!(host.sent.len(), 2);
    host.deliver_http(401, None);
    assert!(host.out.recover.is_none());
    assert_eq!(host.out.finish[0].status, 401);
    host.out.clear();
    host.submit(3);
    assert_eq!(host.sent.len(), 3);
}

#[test]
fn sim_restart_code_starts_one_restart() {
    let mut host = Host::ready(54);
    host.submit(1);
    host.submit(2);
    host.deliver_http(401, Some(40_100));
    assert_eq!(host.recover_sends, 1);
    assert_eq!(
        host.out.recover.as_ref().map(|recover| recover.kind),
        Some(RecoverKind::Restart)
    );
}
