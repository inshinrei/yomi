use yomi_net::{
    EtagPollConfig, EtagPoller, HostOutcome, HostResult, NetMachine, NetOut, PollSpec, Target,
};

use crate::alloc::NoAllocGuard;

fn etag_304_mutation_site() {}

const LONG_ETAG: &str = "\"0123456789abcdef0123456789abcd\"";

#[test]
fn http_304_path_from_host_outcome_to_reschedule_allocates_nothing() {
    let mut net = NetMachine::default();
    let mut net_out = NetOut::new();
    net_out.send.reserve(4);
    net_out.abort.reserve(4);
    net_out.finish.reserve(4);
    net.set_online(true, 0, &mut net_out);
    net.set_api_base(Some("https://api.example".into()), 0, &mut net_out);
    net.set_session_live(true, 0, &mut net_out);
    let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT, 20);
    poller.set_session_live(true, 0, &mut net, &mut net_out);
    poller.set_online(true, 0, &mut net, &mut net_out);
    poller
        .add(
            PollSpec {
                key: 1,
                interval_ms: 1_000,
                pause_when_hidden: true,
                last_etag: Some(LONG_ETAG.into()),
            },
            Target::Session("/v1/state".into()),
            0,
        )
        .unwrap();
    poller.drive(&mut net, 0, &mut net_out);
    let send = net_out.send.last().unwrap().clone();
    net_out.clear();
    let outcome = HostOutcome {
        req_id: send.req_id,
        cancel_gen: send.cancel_gen,
        retry_after_ms: None,
        auth: yomi_net::AuthClass::NotAuth,
        result: HostResult::Http {
            status: 304,
            body: Vec::new(),
            etag: Some(LONG_ETAG.into()),
        },
        upload_offset: None,
        upload_url: None,
    };
    {
        let _guard = NoAllocGuard::new();
        etag_304_mutation_site();
        net.on_outcome(outcome, 1, 0, &mut net_out);
        let finish = net_out.finish.last().unwrap();
        poller
            .on_finish(finish, 1, |_, _, _| Ok::<(), ()>(()))
            .unwrap();
        let _due = poller.next_due_ms();
    }
    assert_eq!(poller.next_due_ms(), Some(1 + 2_000));
}
