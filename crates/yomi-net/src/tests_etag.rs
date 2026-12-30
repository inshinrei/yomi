use alloc::vec::Vec;

use crate::tests_support::ready;
use crate::{
    EtagPollConfig, EtagPollOut, EtagPoller, FinishKind, HostOutcome, HostResult, NetMachine,
    NetOut, PollSpec, Target,
};

fn spec(key: u32) -> PollSpec {
    PollSpec {
        key,
        interval_ms: 1_000,
        pause_when_hidden: true,
        last_etag: None,
        next_due_ms: 0,
    }
}

struct Rig {
    net: NetMachine,
    poller: EtagPoller,
    net_out: NetOut,
    poll_out: EtagPollOut,
}

impl Rig {
    fn ready() -> Self {
        let mut net = NetMachine::default();
        ready(&mut net);
        let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT);
        let mut net_out = NetOut::new();
        poller.set_session_live(true, 0, &mut net, &mut net_out);
        poller.set_online(true, 0, &mut net, &mut net_out);
        Self {
            net,
            poller,
            net_out,
            poll_out: EtagPollOut::new(),
        }
    }

    fn add(&mut self, key: u32, now: u64) {
        self.poller
            .upsert(spec(key), Target::Session("/v1/state".into()), now)
            .unwrap();
        self.poller.drive(&mut self.net, now, &mut self.net_out);
    }

    fn reply(&mut self, status: u16, etag: Option<&str>, now: u64) {
        let send = self.net_out.send.last().expect("send").clone();
        self.net_out.clear();
        self.net.on_outcome(
            HostOutcome {
                req_id: send.req_id,
                cancel_gen: send.cancel_gen,
                result: HostResult::Http {
                    status,
                    body: if status == 304 {
                        Vec::new()
                    } else {
                        b"{}".to_vec()
                    },
                    etag: etag.map(Into::into),
                },
            },
            now,
            0,
            &mut self.net_out,
        );
        let finish = self.net_out.finish.last().expect("finish").clone();
        self.poll_out.clear();
        self.poller.on_finish(&finish, now, 0, &mut self.poll_out);
    }
}

#[test]
fn first_poll_sends_no_if_none_match() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    assert_eq!(rig.net_out.send.len(), 1);
    assert!(
        rig.net_out.send[0]
            .headers
            .iter()
            .all(|(name, _)| name != "If-None-Match")
    );
}

#[test]
fn etag_is_adopted_only_after_apply() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.reply(200, Some("\"v1\""), 1);
    assert_eq!(rig.poll_out.apply.len(), 1);
    assert_eq!(rig.poller.spec(1).unwrap().last_etag, None);
    rig.poller.applied(1, 1).unwrap();
    assert_eq!(
        rig.poller.spec(1).unwrap().last_etag.as_deref(),
        Some("\"v1\"")
    );
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 1_001, &mut rig.net_out);
    assert_eq!(
        rig.net_out.send[0]
            .headers
            .iter()
            .find(|(name, _)| name == "If-None-Match")
            .map(|(_, value)| value.as_str()),
        Some("\"v1\"")
    );
}

#[test]
fn failed_apply_keeps_the_previous_etag() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.reply(200, Some("\"v1\""), 1);
    rig.poller.applied(1, 1).unwrap();
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 1_001, &mut rig.net_out);
    rig.reply(200, Some("\"v2\""), 1_002);
    rig.poller.apply_failed(1, 1_002, 0).unwrap();
    assert_eq!(
        rig.poller.spec(1).unwrap().last_etag.as_deref(),
        Some("\"v1\"")
    );
}

#[test]
fn http_304_skips_apply_and_stretches_the_interval() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.reply(200, Some("\"v1\""), 1);
    rig.poller.applied(1, 1).unwrap();
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 1_001, &mut rig.net_out);
    rig.reply(304, None, 1_002);
    assert!(rig.poll_out.apply.is_empty());
    assert_eq!(rig.poller.next_due_ms(), Some(1_002 + 2_000));
}

#[test]
fn hidden_pauses_and_visible_polls_when_overdue() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    let cancel_gen = rig.net_out.send[0].cancel_gen;
    rig.net_out.clear();
    rig.poller
        .set_visible(false, 1, &mut rig.net, &mut rig.net_out);
    assert_eq!(rig.net_out.abort[0].cancel_gen, cancel_gen);
    assert!(rig.poller.next_due_ms().is_none());
    rig.net_out.clear();
    rig.poller
        .set_visible(true, 5, &mut rig.net, &mut rig.net_out);
    rig.poller.drive(&mut rig.net, 5, &mut rig.net_out);
    assert_eq!(rig.net_out.send.len(), 1);
}

#[test]
fn unconditional_304_is_an_error() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    machine
        .submit(crate::tests_support::anonymous(3), 0, &mut out)
        .unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 3,
            cancel_gen,
            result: HostResult::Http {
                status: 304,
                body: Vec::new(),
                etag: None,
            },
        },
        1,
        0,
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Http);
    assert_eq!(out.finish[0].status, 304);
}

#[test]
fn conditional_304_finishes_ok_and_carries_etag() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    let mut call = crate::tests_support::anonymous(4);
    call.headers.push(("If-None-Match".into(), "\"v1\"".into()));
    machine.submit(call, 0, &mut out).unwrap();
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: 4,
            cancel_gen,
            result: HostResult::Http {
                status: 304,
                body: Vec::new(),
                etag: Some("\"v1\"".into()),
            },
        },
        1,
        0,
        &mut out,
    );
    assert_eq!(out.finish[0].kind, FinishKind::Ok);
    assert_eq!(out.finish[0].etag.as_deref(), Some("\"v1\""));
}

#[test]
fn invalid_etag_is_rejected_on_upsert() {
    let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT);
    let mut bad = spec(9);
    bad.last_etag = Some("\"bad\netag\"".into());
    assert_eq!(
        poller.upsert(bad, Target::Anonymous("https://poll.example/x".into()), 0),
        Err(crate::EtagPollError::Target)
    );
}

#[test]
fn reset_session_drops_specs_and_etags() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.reply(200, Some("\"v1\""), 1);
    rig.poller.applied(1, 1).unwrap();
    rig.poller.reset_session(&mut rig.net, &mut rig.net_out);
    assert!(rig.poller.spec(1).is_none());
    assert!(rig.poller.next_due_ms().is_none());
}

#[test]
fn spec_cap_returns_full() {
    let mut poller = EtagPoller::new(EtagPollConfig {
        max_specs: 1,
        ..EtagPollConfig::DEFAULT
    });
    poller
        .upsert(
            spec(1),
            Target::Anonymous("https://poll.example/a".into()),
            0,
        )
        .unwrap();
    assert_eq!(
        poller.upsert(
            spec(2),
            Target::Anonymous("https://poll.example/b".into()),
            0
        ),
        Err(crate::EtagPollError::Full)
    );
}
