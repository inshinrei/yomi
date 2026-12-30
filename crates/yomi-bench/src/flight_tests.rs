use yomi_net::{
    FlightKey, HostOutcome, HostResult, HttpCall, HttpMethod, NetMachine, NetOut, RequestBody,
    RetryLimit, Target,
};

use crate::alloc::NoAllocGuard;

fn flight_join_mutation_site() {}

fn call(req_id: u64) -> HttpCall {
    HttpCall {
        req_id,
        method: HttpMethod::Get,
        target: Target::Anonymous("https://cdn.example/p".into()),
        headers: Default::default(),
        body: RequestBody::Bytes(Vec::new()),
        timeout_ms: 1_000,
        retry: RetryLimit::ExtraTries(0),
        dedupe: Some(FlightKey(1)),
        endpoint: None,
    }
}

#[test]
fn follower_join_up_to_four_waiters_allocates_nothing() {
    let mut net = NetMachine::default();
    let mut out = NetOut::new();
    out.send.reserve(8);
    out.abort.reserve(8);
    out.finish.reserve(8);
    net.set_online(true, 0, &mut out);
    for req in 10..18 {
        let mut warm = call(req);
        warm.dedupe = None;
        net.submit(warm, 0, &mut out).unwrap();
        let send = out.send.last().unwrap().clone();
        out.clear();
        net.on_outcome(
            HostOutcome {
                req_id: send.req_id,
                cancel_gen: send.cancel_gen,
                session_gen: send.session_gen,
                retry_after_ms: None,
                auth: yomi_net::AuthClass::NotAuth,
                result: HostResult::Http {
                    status: 200,
                    body: Vec::new(),
                    etag: None,
                },
            },
            1,
            0,
            &mut out,
        );
        out.clear();
    }
    net.submit(call(1), 2, &mut out).unwrap();
    out.clear();
    {
        let _guard = NoAllocGuard::new();
        flight_join_mutation_site();
        net.submit(call(2), 2, &mut out).unwrap();
        net.submit(call(3), 2, &mut out).unwrap();
        net.submit(call(4), 2, &mut out).unwrap();
    }
    assert!(out.send.is_empty());
    assert!(out.finish.is_empty());
}
