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
    out.send.reserve(16);
    out.abort.reserve(16);
    out.finish.reserve(16);
    net.set_online(true, 0, &mut out);
    for req in 10..18 {
        let mut warm = call(req);
        warm.dedupe = None;
        net.submit(warm, 0, &mut out).unwrap();
    }
    let sends = out.send.clone();
    out.clear();
    for send in sends {
        net.on_outcome(
            HostOutcome::plain(
                send.req_id,
                send.cancel_gen,
                HostResult::Http {
                    status: 200,
                    body: Vec::new(),
                    etag: None,
                },
            ),
            1,
            0,
            &mut out,
        );
    }
    out.clear();
    net.submit(call(1), 2, &mut out).unwrap();
    out.clear();
    let follower_two = call(2);
    let follower_three = call(3);
    let follower_four = call(4);
    {
        let _guard = NoAllocGuard::new();
        flight_join_mutation_site();
        net.submit(follower_two, 2, &mut out).unwrap();
        net.submit(follower_three, 2, &mut out).unwrap();
        net.submit(follower_four, 2, &mut out).unwrap();
    }
    assert!(out.send.is_empty());
    assert!(out.finish.is_empty());
}
