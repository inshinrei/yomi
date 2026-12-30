use alloc::vec::Vec;

use crate::tests_support::ready;
use crate::{
    EtagPollConfig, EtagPoller, FinishKind, HostOutcome, HostResult, NetMachine, NetOut, PollSpec,
    Target,
};

fn spec(key: u32) -> PollSpec {
    PollSpec {
        key,
        interval_ms: 1_000,
        pause_when_hidden: true,
        last_etag: None,
    }
}

struct Rig {
    net: NetMachine,
    poller: EtagPoller,
    net_out: NetOut,
    applied: u32,
}

impl Rig {
    fn ready() -> Self {
        let mut net = NetMachine::default();
        ready(&mut net);
        let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT, 40);
        let mut net_out = NetOut::new();
        poller.set_session_live(true, 0, &mut net, &mut net_out);
        poller.set_online(true, 0, &mut net, &mut net_out);
        Self {
            net,
            poller,
            net_out,
            applied: 0,
        }
    }

    fn add(&mut self, key: u32, now: u64) {
        self.poller
            .add(spec(key), Target::Session("/v1/state".into()), now)
            .unwrap();
        self.poller.drive(&mut self.net, now, &mut self.net_out);
    }

    fn reply(&mut self, status: u16, etag: Option<&str>, now: u64) -> bool {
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
        self.poller
            .on_finish(&finish, now, |_, _, _| {
                self.applied = self.applied.saturating_add(1);
                Ok::<(), ()>(())
            })
            .unwrap()
    }
}

#[test]
fn first_poll_sends_no_if_none_match() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    assert_eq!(rig.net_out.send.len(), 1);
    assert_eq!(rig.net_out.send[0].req_id, 40);
    assert!(
        rig.net_out.send[0]
            .headers
            .iter()
            .all(|(name, _)| name != "If-None-Match")
    );
}

#[test]
fn etag_is_adopted_only_after_successful_apply() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    assert!(rig.reply(200, Some("\"v1\""), 1));
    assert_eq!(rig.applied, 1);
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
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 1_001, &mut rig.net_out);
    let send = rig.net_out.send.last().unwrap().clone();
    rig.net_out.clear();
    rig.net.on_outcome(
        HostOutcome {
            req_id: send.req_id,
            cancel_gen: send.cancel_gen,
            result: HostResult::Http {
                status: 200,
                body: b"{}".to_vec(),
                etag: Some("\"v2\"".into()),
            },
        },
        1_002,
        0,
        &mut rig.net_out,
    );
    let finish = rig.net_out.finish.last().unwrap().clone();
    assert_eq!(
        rig.poller.on_finish(&finish, 1_002, |_, _, _| Err(())),
        Err(())
    );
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
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 1_001, &mut rig.net_out);
    let applied = rig.applied;
    rig.reply(304, None, 1_002);
    assert_eq!(rig.applied, applied);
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
fn unconditional_304_is_success_on_net_machine_and_failure_for_the_poller() {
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
    assert_eq!(out.finish[0].kind, FinishKind::Ok);
    assert_eq!(out.finish[0].status, 304);

    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.reply(304, None, 1);
    assert_eq!(rig.applied, 0);
    assert_eq!(rig.poller.next_due_ms(), Some(1_001));
}

fn take_ok(rig: &mut Rig, now: u64) -> crate::NetFinish {
    let send = rig.net_out.send.last().unwrap().clone();
    rig.net_out.clear();
    rig.net.on_outcome(
        HostOutcome {
            req_id: send.req_id,
            cancel_gen: send.cancel_gen,
            result: HostResult::Http {
                status: 200,
                body: b"stale".to_vec(),
                etag: Some("\"stale\"".into()),
            },
        },
        now,
        0,
        &mut rig.net_out,
    );
    rig.net_out.finish.last().unwrap().clone()
}

fn ignore_stale(rig: &mut Rig, stale: &crate::NetFinish, key: u32, now: u64) {
    assert_ne!(rig.net_out.send.last().unwrap().req_id, stale.req_id);
    let claimed = rig.poller.on_finish(stale, now, |_, _, _| {
        rig.applied = rig.applied.saturating_add(1);
        Ok::<(), ()>(())
    });
    assert_eq!(claimed, Ok(false));
    assert_eq!(rig.applied, 0);
    assert_eq!(rig.poller.spec(key).unwrap().last_etag, None);
}

#[test]
fn remove_add_ignores_an_undelivered_finish() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    let stale = take_ok(&mut rig, 1);
    rig.poller.remove(1, &mut rig.net, &mut rig.net_out);
    rig.add(2, 1);
    ignore_stale(&mut rig, &stale, 2, 1);
}

#[test]
fn reset_add_ignores_an_undelivered_finish() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    let stale = take_ok(&mut rig, 1);
    rig.poller.reset_session(&mut rig.net, &mut rig.net_out);
    rig.poller
        .set_session_live(true, 1, &mut rig.net, &mut rig.net_out);
    rig.add(1, 1);
    ignore_stale(&mut rig, &stale, 1, 1);
}

#[test]
fn pause_resume_ignores_an_undelivered_finish() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    let stale = take_ok(&mut rig, 1);
    rig.poller
        .set_paused(true, 1, &mut rig.net, &mut rig.net_out);
    rig.poller
        .set_paused(false, 2, &mut rig.net, &mut rig.net_out);
    rig.poller.drive(&mut rig.net, 2, &mut rig.net_out);
    ignore_stale(&mut rig, &stale, 1, 2);
}

#[test]
fn two_hundred_without_etag_clears_the_held_etag() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.reply(200, Some("\"v1\""), 1);
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 1_001, &mut rig.net_out);
    rig.reply(200, None, 1_002);
    assert_eq!(rig.poller.spec(1).unwrap().last_etag, None);
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 2_002, &mut rig.net_out);
    assert!(
        rig.net_out.send[0]
            .headers
            .iter()
            .all(|(name, _)| name != "If-None-Match")
    );
}

#[test]
fn two_hundred_after_stretch_resets_the_wait() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.reply(200, Some("\"v1\""), 1);
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 1_001, &mut rig.net_out);
    rig.reply(304, None, 1_002);
    assert_eq!(rig.poller.next_due_ms(), Some(1_002 + 2_000));
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 3_002, &mut rig.net_out);
    rig.reply(200, Some("\"v2\""), 3_003);
    assert_eq!(rig.poller.next_due_ms(), Some(3_003 + 1_000));
}

#[test]
fn outside_cancel_backs_off_instead_of_resending() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    let req_id = rig.net_out.send[0].req_id;
    rig.net_out.clear();
    rig.net.cancel(req_id, &mut rig.net_out);
    let finish = rig.net_out.finish.last().unwrap().clone();
    assert_eq!(finish.kind, FinishKind::Cancelled);
    assert!(
        rig.poller
            .on_finish(&finish, 5, |_, _, _| Ok::<(), ()>(()))
            .unwrap()
    );
    assert_eq!(rig.poller.next_due_ms(), Some(1_005));
    rig.net_out.clear();
    rig.poller.drive(&mut rig.net, 5, &mut rig.net_out);
    assert!(rig.net_out.send.is_empty());
}

#[test]
fn invalid_etag_is_rejected_on_add() {
    let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT, 1);
    let mut bad = spec(9);
    bad.last_etag = Some("\"bad\netag\"".into());
    assert_eq!(
        poller.add(bad, Target::Anonymous("https://poll.example/x".into()), 0),
        Err(crate::EtagPollError::Target)
    );
}

#[test]
fn reset_session_drops_specs_and_etags() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.reply(200, Some("\"v1\""), 1);
    rig.poller.reset_session(&mut rig.net, &mut rig.net_out);
    assert!(rig.poller.spec(1).is_none());
    assert!(rig.poller.next_due_ms().is_none());
}

#[test]
fn spec_cap_and_duplicate_add() {
    let mut poller = EtagPoller::new(
        EtagPollConfig {
            max_specs: 1,
            ..EtagPollConfig::DEFAULT
        },
        1,
    );
    poller
        .add(
            spec(1),
            Target::Anonymous("https://poll.example/a".into()),
            0,
        )
        .unwrap();
    assert_eq!(
        poller.add(
            spec(1),
            Target::Anonymous("https://poll.example/a".into()),
            0
        ),
        Err(crate::EtagPollError::Duplicate)
    );
    assert_eq!(
        poller.add(
            spec(2),
            Target::Anonymous("https://poll.example/b".into()),
            0
        ),
        Err(crate::EtagPollError::Full)
    );
}

#[test]
fn remove_suspend_offline_and_failure_backoff() {
    let mut rig = Rig::ready();
    rig.add(1, 0);
    rig.net_out.clear();
    rig.poller.remove(1, &mut rig.net, &mut rig.net_out);
    assert!(rig.poller.spec(1).is_none());
    assert_eq!(rig.net_out.abort.len(), 1);

    rig.add(2, 0);
    rig.net_out.clear();
    rig.poller
        .set_paused(true, 1, &mut rig.net, &mut rig.net_out);
    assert_eq!(rig.net_out.abort.len(), 1);
    assert!(rig.poller.next_due_ms().is_none());
    rig.poller
        .set_paused(false, 2, &mut rig.net, &mut rig.net_out);
    rig.poller.drive(&mut rig.net, 2, &mut rig.net_out);
    assert_eq!(rig.net_out.send.len(), 1);

    rig.net_out.clear();
    rig.poller
        .set_online(false, 3, &mut rig.net, &mut rig.net_out);
    assert!(rig.poller.next_due_ms().is_none());
    rig.poller
        .set_online(true, 4, &mut rig.net, &mut rig.net_out);
    rig.poller.drive(&mut rig.net, 4, &mut rig.net_out);

    let send = rig.net_out.send.last().unwrap().clone();
    rig.net_out.clear();
    rig.net.on_outcome(
        HostOutcome {
            req_id: send.req_id,
            cancel_gen: send.cancel_gen,
            result: HostResult::Http {
                status: 503,
                body: Vec::new(),
                etag: None,
            },
        },
        4,
        0,
        &mut rig.net_out,
    );
    // GET retries inside NetMachine; exhaust by feeding failures until finish.
    for _ in 0..4 {
        if !rig.net_out.finish.is_empty() {
            break;
        }
        let due = rig.net.next_due_ms().expect("retry");
        rig.net.tick(due, 0, &mut rig.net_out);
        let send = rig.net_out.send.last().unwrap().clone();
        rig.net_out.send.clear();
        rig.net.on_outcome(
            HostOutcome {
                req_id: send.req_id,
                cancel_gen: send.cancel_gen,
                result: HostResult::Http {
                    status: 503,
                    body: Vec::new(),
                    etag: None,
                },
            },
            due,
            0,
            &mut rig.net_out,
        );
    }
    let finish = rig.net_out.finish.last().unwrap().clone();
    assert!(
        rig.poller
            .on_finish(&finish, 20_000, |_, _, _| Ok::<(), ()>(()))
            .unwrap()
    );
    assert_eq!(rig.poller.next_due_ms(), Some(21_000));
}

#[test]
fn anonymous_poll_does_not_wait_for_session() {
    let mut net = NetMachine::default();
    let mut net_out = NetOut::new();
    net.set_online(true, 0, &mut net_out);
    let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT, 7);
    poller.set_online(true, 0, &mut net, &mut net_out);
    poller
        .add(
            spec(1),
            Target::Anonymous("https://poll.example/x".into()),
            0,
        )
        .unwrap();
    poller.drive(&mut net, 0, &mut net_out);
    assert_eq!(net_out.send.len(), 1);
    assert_eq!(net_out.send[0].req_id, 7);
}

#[test]
fn unmatched_finish_is_not_claimed() {
    let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT, 1);
    let finish = crate::NetFinish {
        req_id: 99,
        status: 200,
        kind: FinishKind::Ok,
        body: Vec::new(),
        etag: None,
    };
    let claimed = poller.on_finish(&finish, 0, |_, _, _| Ok::<(), ()>(()));
    assert_eq!(claimed, Ok(false));
}
