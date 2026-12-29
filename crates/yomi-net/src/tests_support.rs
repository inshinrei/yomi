use alloc::vec::Vec;

use crate::{
    HostOutcome, HostResult, HttpCall, HttpMethod, NetMachine, NetOut, RequestBody, RequestScope,
};

pub fn call(req_id: u64, scope: RequestScope) -> HttpCall {
    let url = match scope {
        RequestScope::Session => "/v1/ping",
        RequestScope::Anonymous => "https://cdn.example/asset",
    };
    HttpCall {
        req_id,
        method: HttpMethod::Get,
        url: url.into(),
        headers: Default::default(),
        body: RequestBody::Bytes(Vec::new()),
        timeout_ms: 0,
        scope,
    }
}

pub fn ready(machine: &mut NetMachine) {
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine.set_api_base(Some("https://api.example".into()), 0, &mut out);
    machine.set_session_live(true, 0, &mut out);
}

pub fn send_gen(out: &NetOut) -> yomi_prim::CancelGen {
    out.send.first().expect("send").cancel_gen
}

pub fn http(req_id: u64, cancel_gen: yomi_prim::CancelGen, status: u16) -> HostOutcome {
    HostOutcome {
        req_id,
        cancel_gen,
        result: HostResult::Http {
            status,
            body: Vec::new(),
        },
    }
}
