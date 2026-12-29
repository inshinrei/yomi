use crate::{ClockPort, Sim};
use compact_str::CompactString;
use yomi_core::{
    CommandBytes, CoreEngine, CoreError, DomainReducer, Effect, Event, NetEffect, StepCtx,
};
use yomi_net::{
    ApiHealth, FinishKind, HttpMethod, HttpRoute, NetMachine, NetOut, RequestScope,
    decode_finish_prefix, finish_event,
};

struct NetReducer {
    last_kind: Option<FinishKind>,
    last_status: u16,
}

impl DomainReducer for NetReducer {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        let req_id = cmd.first().copied().unwrap_or(1) as u64;
        ctx.emit(Effect::Net(NetEffect {
            req_id,
            body: cmd.to_vec(),
        }))
    }

    fn on_inbound_batch(
        &mut self,
        _ctx: &mut StepCtx<'_>,
        _decoded_events: &[u8],
    ) -> Result<(), CoreError> {
        Ok(())
    }

    fn on_net_result(
        &mut self,
        _ctx: &mut StepCtx<'_>,
        _req_id: u64,
        outcome: &[u8],
    ) -> Result<(), CoreError> {
        let (status, kind, _) = decode_finish_prefix(outcome).ok_or(CoreError::BadPayload)?;
        self.last_status = status;
        self.last_kind = Some(kind);
        Ok(())
    }
}

fn route() -> HttpRoute {
    HttpRoute {
        method: HttpMethod::Get,
        url: CompactString::from("https://api.example/v1/ping"),
        headers: Default::default(),
        timeout_ms: 0,
        scope: RequestScope::Session,
        session_gen: 0,
    }
}

fn drive_offline(sim: &mut Sim) -> FinishKind {
    let mut engine = CoreEngine::new(NetReducer {
        last_kind: None,
        last_status: 0,
    });
    let mut effects = Vec::new();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![1]),
            },
            sim.clock(),
            &mut effects,
        )
        .unwrap();
    let Effect::Net(effect) = effects.remove(0) else {
        panic!("core emits Effect::Net");
    };
    let mut machine = NetMachine::with_defaults();
    let mut out = Vec::new();
    machine
        .submit_core(effect, route(), sim.clock(), &mut out)
        .unwrap();
    match out.remove(0) {
        NetOut::Finish(finish) => finish.kind,
        NetOut::Send(_) => panic!("offline must finish"),
    }
}

#[test]
fn sim_offline_fast_fail_from_core_ticket() {
    let mut sim = Sim::new(21);
    assert_eq!(drive_offline(&mut sim), FinishKind::Offline);
}

#[test]
fn sim_five_retryable_failures_trip_health() {
    let mut sim = Sim::new(22);
    let mut machine = NetMachine::with_defaults();
    let mut out = Vec::new();
    machine.set_online(true, sim.clock(), &mut out);
    machine.set_api_url_ready(true, &mut out);
    machine.set_session_live(true, &mut out);
    for req in 1..=5 {
        machine
            .submit_core(
                NetEffect {
                    req_id: req,
                    body: Vec::new(),
                },
                route(),
                sim.clock(),
                &mut out,
            )
            .unwrap();
        let cancel_gen = out.iter().find_map(|item| match item {
            NetOut::Send(effect) => Some(effect.cancel_gen),
            NetOut::Finish(_) => None,
        });
        let cancel_gen = cancel_gen.expect("send");
        out.clear();
        machine.on_outcome(
            yomi_net::HostOutcome::Http {
                req_id: req,
                cancel_gen,
                session_gen: 0,
                status: 503,
                body: Vec::new(),
            },
            sim.clock(),
            0,
            &mut out,
        );
        sim.advance(1).unwrap();
        out.clear();
    }
    assert_eq!(machine.health(), ApiHealth::Unavailable);
}

#[test]
fn sim_ring_keeps_fifty_and_core_sees_finish() {
    let mut sim = Sim::new(23);
    let mut machine = NetMachine::with_defaults();
    let mut out = Vec::new();
    for req in 1..=51 {
        machine
            .submit_core(
                NetEffect {
                    req_id: req,
                    body: Vec::new(),
                },
                route(),
                sim.clock(),
                &mut out,
            )
            .unwrap();
        out.clear();
        sim.advance(1).unwrap();
    }
    assert_eq!(machine.errors().len(), 50);
    assert_eq!(machine.errors().get(0).unwrap().req_id, 2);

    let mut engine = CoreEngine::new(NetReducer {
        last_kind: None,
        last_status: 0,
    });
    let finish = yomi_net::NetFinish {
        req_id: 9,
        status: 0,
        kind: FinishKind::Offline,
        body: Vec::new(),
    };
    let mut effects = Vec::new();
    engine
        .step(finish_event(finish), sim.clock(), &mut effects)
        .unwrap();
    assert_eq!(engine.reducer().last_kind, Some(FinishKind::Offline));
}
