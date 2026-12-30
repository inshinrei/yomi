use alloc::vec::Vec;

use crate::{
    AuthClass, HostOutcome, HostResult, HttpCall, HttpMethod, HttpRequestEffect, NetMachine,
    NetOut, RequestBody, RetryLimit, Target,
};

pub fn session(req_id: u64) -> HttpCall {
    HttpCall {
        req_id,
        method: HttpMethod::Get,
        target: Target::Session("/v1/ping".into()),
        headers: Default::default(),
        body: RequestBody::Bytes(Vec::new()),
        timeout_ms: 0,
        retry: RetryLimit::MethodDefault,
        dedupe: None,
        endpoint: None,
    }
}

pub fn anonymous(req_id: u64) -> HttpCall {
    HttpCall {
        req_id,
        method: HttpMethod::Get,
        target: Target::Anonymous("https://cdn.example/asset".into()),
        headers: Default::default(),
        body: RequestBody::Bytes(Vec::new()),
        timeout_ms: 0,
        retry: RetryLimit::MethodDefault,
        dedupe: None,
        endpoint: None,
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
    HostOutcome::plain(
        req_id,
        cancel_gen,
        HostResult::Http {
            status,
            body: Vec::new(),
            etag: None,
        },
    )
}

pub fn classified(
    req_id: u64,
    send: &HttpRequestEffect,
    status: u16,
    auth: AuthClass,
) -> HostOutcome {
    let mut outcome = http(req_id, send.cancel_gen, status);
    outcome.auth = auth;
    outcome
}
