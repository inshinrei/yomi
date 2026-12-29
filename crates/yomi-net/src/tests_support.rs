use crate::{
    HostOutcome, HttpCall, HttpMethod, HttpRoute, NetMachine, NetOut, RequestBody, RequestScope,
};
use compact_str::CompactString;

pub fn route(scope: RequestScope) -> HttpRoute {
    HttpRoute {
        method: HttpMethod::Get,
        url: CompactString::from("https://api.example/v1/ping"),
        headers: Default::default(),
        timeout_ms: 0,
        scope,
        session_gen: 0,
    }
}

pub fn call(req_id: u64, scope: RequestScope) -> HttpCall {
    HttpCall {
        req_id,
        route: route(scope),
        body: RequestBody::Empty,
    }
}

pub fn ready(machine: &mut NetMachine) {
    let mut out = Vec::new();
    machine.set_online(true, 0, &mut out);
    machine.set_api_url_ready(true, &mut out);
    machine.set_session_live(true, &mut out);
}

pub fn send_gen(out: &[NetOut]) -> yomi_prim::CancelGen {
    out.iter()
        .find_map(|item| match item {
            NetOut::Send(effect) => Some(effect.cancel_gen),
            NetOut::Finish(_) => None,
        })
        .expect("send")
}

pub fn http(req_id: u64, cancel_gen: yomi_prim::CancelGen, status: u16) -> HostOutcome {
    HostOutcome::Http {
        req_id,
        cancel_gen,
        session_gen: 0,
        status,
        body: Vec::new(),
    }
}

pub fn finishes(out: &[NetOut]) -> Vec<&crate::NetFinish> {
    out.iter()
        .filter_map(|item| match item {
            NetOut::Finish(finish) => Some(finish),
            NetOut::Send(_) => None,
        })
        .collect()
}

pub fn sends(out: &[NetOut]) -> usize {
    out.iter()
        .filter(|item| matches!(item, NetOut::Send(_)))
        .count()
}
