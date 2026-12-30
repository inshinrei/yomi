#![cfg(test)]

use yomi_net::{
    AuthClass, FinishKind, HostOutcome, HostResult, HttpCall, HttpMethod, HttpRequestEffect,
    NetMachine, NetOut, RecoverKind, RecoverResult, RequestBody, RetryLimit, Target,
};

use crate::{ClockPort, Delivery, NetPort, ReqId, Sim};

/// App codec classifier. `yomi-net` never sees these codes.
fn classify(status: u16, app_code: Option<u32>) -> AuthClass {
    match (status, app_code) {
        (_, Some(40_300)) => AuthClass::NotAuth,
        (_, Some(40_107)) => AuthClass::RefreshCredentials,
        (_, Some(40_100 | 40_200)) => AuthClass::RestartSession,
        (401 | 403, None) => AuthClass::NotAuth,
        _ => AuthClass::NotAuth,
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
        if self.out.recover.is_some() {
            self.recover_sends = self.recover_sends.saturating_add(1);
        }
        for effect in self.out.send.drain(..) {
            let req = self.sim.submit(effect.req_id).unwrap();
            self.sent.push((req, effect));
        }
    }

    fn deliver_http(&mut self, status: u16, app_code: Option<u32>) {
        let delivered = self.sim.drain().unwrap();
        for delivery in delivered {
            self.reply(delivery, status, app_code);
        }
        self.flush();
    }

    fn reply(&mut self, delivery: Delivery, status: u16, app_code: Option<u32>) {
        let Some((_, effect)) = self.sent.iter().find(|(req, _)| *req == delivery.req) else {
            return;
        };
        let _ = delivery.answer;
        let outcome = HostOutcome {
            req_id: effect.req_id,
            cancel_gen: effect.cancel_gen,
            session_gen: effect.session_gen,
            retry_after_ms: None,
            auth: classify(status, app_code),
            result: HostResult::Http {
                status,
                body: Vec::new(),
                etag: None,
            },
        };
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
            session_gen: recover.session_gen,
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
fn sim_classifier_maps_restart_codes() {
    assert_eq!(classify(401, Some(40_100)), AuthClass::RestartSession);
    assert_eq!(classify(401, Some(40_200)), AuthClass::RestartSession);
    assert_eq!(classify(403, None), AuthClass::NotAuth);
}
