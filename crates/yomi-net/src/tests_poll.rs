use alloc::vec::Vec;

use crate::poll_url::poll_url_ok;
use crate::{HostOutcome, HostResult, LongPollMachine, PollConfig, PollOut, PollSplit};

pub(crate) const POLL_REQ: u64 = 9;
pub(crate) const CURSOR1: &str = "https://poll.example/fetch?cursor=1";
pub(crate) const CURSOR2: &str = "https://poll.example/fetch?cursor=2";

pub(crate) fn machine() -> LongPollMachine {
    LongPollMachine::new(POLL_REQ, PollConfig::DEFAULT, &[]).unwrap()
}

pub(crate) fn ready(machine: &mut LongPollMachine, out: &mut PollOut) {
    machine.set_session_live(true, 0, out);
    machine.set_online(true, 0, out);
    machine.restore_url(CURSOR1, 0, out).unwrap();
}

pub(crate) fn ok(out: &PollOut, body: Vec<u8>) -> HostOutcome {
    let send = out.send.last().expect("send");
    HostOutcome {
        req_id: send.req_id,
        cancel_gen: send.cancel_gen,
        retry_after_ms: None,
        auth: crate::AuthClass::NotAuth,
        result: HostResult::Http {
            status: 200,
            body,
            etag: None,
        },
        upload_offset: None,
        upload_url: None,
    }
}

pub(crate) fn split(url: Option<&str>, events: usize, delay: u32) -> PollSplit {
    PollSplit {
        next_url: url.map(Into::into),
        events: (0..events)
            .map(|index| (index as u64).to_le_bytes().to_vec())
            .collect(),
        fetch_timeout_ms: 30_000,
        next_delay_ms: delay,
    }
}

fn accept(machine: &mut LongPollMachine, out: &mut PollOut, split: PollSplit, now_ms: u64) {
    machine.on_outcome(ok(out, Vec::new()), now_ms, out, |_| Ok(split));
}

pub(crate) fn commit_ok(
    machine: &mut LongPollMachine,
    out: &mut PollOut,
    now_ms: u64,
) -> (usize, Option<alloc::string::String>) {
    let mut seen = 0;
    let mut url = None;
    machine
        .flush(now_ms, out, |batch| {
            seen = batch.events().len();
            url = batch.cursor().map(alloc::string::String::from);
            Ok::<(), ()>(())
        })
        .unwrap();
    (seen, url)
}

#[test]
fn hold_timeout_on_the_effect_may_exceed_120s() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    assert_eq!(out.send[0].req_id, POLL_REQ);
    assert_eq!(out.send[0].timeout_ms, 45_000);
    accept(
        &mut poll,
        &mut out,
        PollSplit {
            next_url: None,
            events: Vec::new(),
            fetch_timeout_ms: 200_000,
            next_delay_ms: 0,
        },
        1,
    );
    let due = poll.next_due_ms().unwrap();
    commit_ok(&mut poll, &mut out, due);
    assert_eq!(out.send.last().unwrap().timeout_ms, 215_000);
    assert!(out.send.last().unwrap().timeout_ms > 120_000);
}

#[test]
fn url_boundary_rejects_empty_relative_and_over_cap() {
    assert!(poll_url_ok(CURSOR1));
    assert!(poll_url_ok("http://poll.example/a"));
    assert!(!poll_url_ok(""));
    assert!(!poll_url_ok("/fetch"));
    assert!(!poll_url_ok("ftp://poll.example/a"));
    assert!(!poll_url_ok("https://user:secret@poll.example/a"));
    assert!(!poll_url_ok("https://poll.example/a b"));
    assert!(!poll_url_ok("https://poll.example/a\\b"));
    let mut long = alloc::string::String::from("https://poll.example/");
    long.push_str(&"a".repeat(2_048));
    assert!(!poll_url_ok(&long));
}

#[test]
fn next_poll_waits_until_the_response_is_committed() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    accept(&mut poll, &mut out, split(Some(CURSOR2), 1, 0), 1);
    out.clear();
    poll.tick(1, &mut out);
    assert!(out.send.is_empty());
    assert_eq!(poll.fetch_base_url(), CURSOR1);
    let due = poll.next_due_ms().unwrap();
    let (count, url) = commit_ok(&mut poll, &mut out, due);
    assert_eq!(count, 1);
    assert_eq!(url.as_deref(), Some(CURSOR2));
    assert_eq!(poll.fetch_base_url(), CURSOR2);
    assert_eq!(out.send.len(), 1);
    assert_eq!(out.send[0].url, CURSOR2);
}

#[test]
fn failed_flush_keeps_events_and_retries() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    accept(&mut poll, &mut out, split(Some(CURSOR2), 1, 0), 1);
    let due = poll.next_due_ms().unwrap();
    let err = poll.flush(due, &mut out, |batch| {
        assert_eq!(batch.events().len(), 1);
        assert_eq!(batch.cursor(), Some(CURSOR2));
        Err(())
    });
    assert_eq!(err, Err(()));
    assert_eq!(poll.fetch_base_url(), CURSOR1);
    let retry = poll.next_due_ms().unwrap();
    assert!(retry > due);
    out.clear();
    poll.tick(due, &mut out);
    assert!(out.send.is_empty());
    let mut ran = false;
    poll.flush(due, &mut out, |_| {
        ran = true;
        Ok::<(), ()>(())
    })
    .unwrap();
    assert!(!ran);
    let (count, url) = commit_ok(&mut poll, &mut out, retry);
    assert_eq!(count, 1);
    assert_eq!(url.as_deref(), Some(CURSOR2));
}

#[test]
fn split_error_and_foreign_host_back_off() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    poll.on_outcome(ok(&out, Vec::new()), 1, &mut out, |_| {
        Err(crate::PollError::Split)
    });
    assert_eq!(poll.next_due_ms(), Some(1_001));
    out.clear();
    poll.tick(1_001, &mut out);
    assert_eq!(out.send.len(), 1);
    poll.on_outcome(ok(&out, Vec::new()), 1_002, &mut out, |_| {
        Ok(split(Some("https://evil.example/fetch"), 0, 0))
    });
    assert_eq!(poll.next_due_ms(), Some(3_002));
    assert_eq!(poll.fetch_base_url(), CURSOR1);
}

#[test]
fn first_timeout_retries_immediately_and_second_parks() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    let first = out.send[0].clone();
    out.clear();
    poll.on_outcome(
        HostOutcome {
            req_id: first.req_id,
            cancel_gen: first.cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Timeout,
            upload_offset: None,
            upload_url: None,
        },
        10,
        &mut out,
        |_| unreachable!(),
    );
    assert_eq!(out.send.len(), 1);
    assert!(!poll.parked());
    let second = out.send[0].clone();
    out.clear();
    poll.on_outcome(
        HostOutcome {
            req_id: second.req_id,
            cancel_gen: second.cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Timeout,
            upload_offset: None,
            upload_url: None,
        },
        20,
        &mut out,
        |_| unreachable!(),
    );
    assert!(out.send.is_empty());
    assert!(poll.parked());
    assert!(poll.next_due_ms().is_none());
    poll.set_online(true, 21, &mut out);
    assert!(poll.parked());
    poll.resume(21, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn silent_host_expires_the_hold_deadline() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    assert_eq!(poll.next_due_ms(), Some(45_000));
    out.clear();
    poll.tick(44_999, &mut out);
    assert!(out.abort.is_empty());
    poll.tick(45_000, &mut out);
    assert_eq!(out.abort.len(), 1);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn non_2xx_and_transport_back_off_from_1s_to_30s() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    let mut now = 0u64;
    let delays = [1_000u64, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000];
    for (index, delay) in delays.into_iter().enumerate() {
        let send = out.send.last().unwrap().clone();
        out.clear();
        let result = if index == 0 {
            HostResult::Transport
        } else {
            HostResult::Http {
                status: 503,
                body: Vec::new(),
                etag: None,
            }
        };
        poll.on_outcome(
            HostOutcome {
                req_id: send.req_id,
                cancel_gen: send.cancel_gen,
                retry_after_ms: None,
                auth: crate::AuthClass::NotAuth,
                result,
                upload_offset: None,
                upload_url: None,
            },
            now,
            &mut out,
            |_| unreachable!(),
        );
        assert_eq!(poll.next_due_ms(), Some(now + delay));
        now += delay;
        poll.tick(now, &mut out);
        assert_eq!(out.send.len(), 1);
    }
}

#[test]
fn five_hundred_events_are_one_ready_batch() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    accept(&mut poll, &mut out, split(Some(CURSOR2), 500, 0), 1);
    assert_eq!(poll.next_due_ms(), Some(1));
    let (count, url) = commit_ok(&mut poll, &mut out, 1);
    assert_eq!(count, 500);
    assert_eq!(url.as_deref(), Some(CURSOR2));
}

#[test]
fn response_over_five_hundred_holds_the_cursor_until_the_last_batch() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    accept(&mut poll, &mut out, split(Some(CURSOR2), 501, 0), 1);
    let (count, url) = commit_ok(&mut poll, &mut out, 1);
    assert_eq!(count, 500);
    assert!(url.is_none());
    assert_eq!(poll.fetch_base_url(), CURSOR1);
    out.clear();
    poll.tick(1, &mut out);
    assert!(out.send.is_empty());
    let due = poll.next_due_ms().unwrap();
    let (count, url) = commit_ok(&mut poll, &mut out, due);
    assert_eq!(count, 1);
    assert_eq!(url.as_deref(), Some(CURSOR2));
}

#[test]
fn empty_response_writes_only_a_changed_cursor() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    accept(&mut poll, &mut out, split(None, 0, 0), 1);
    let (count, url) = commit_ok(&mut poll, &mut out, 1);
    assert_eq!(count, 0);
    assert_eq!(url.as_deref(), Some(CURSOR1));
    assert_eq!(out.send.last().unwrap().url, CURSOR1);

    accept(&mut poll, &mut out, split(None, 0, 0), 2);
    let mut ran = false;
    poll.flush(2, &mut out, |_| {
        ran = true;
        Ok::<(), ()>(())
    })
    .unwrap();
    assert!(!ran);
    assert_eq!(out.send.last().unwrap().url, CURSOR1);

    let mut changed = machine();
    let mut out = PollOut::new();
    ready(&mut changed, &mut out);
    accept(&mut changed, &mut out, split(Some(CURSOR2), 0, 0), 2);
    let mut ran = false;
    changed
        .flush(2, &mut out, |batch| {
            ran = true;
            assert!(batch.events().is_empty());
            assert_eq!(batch.cursor(), Some(CURSOR2));
            Ok::<(), ()>(())
        })
        .unwrap();
    assert!(ran);
    assert_eq!(changed.fetch_base_url(), CURSOR2);
}

#[test]
fn stale_cancel_gen_is_dropped() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    let first = out.send[0].clone();
    out.clear();
    poll.on_outcome(
        HostOutcome {
            req_id: first.req_id,
            cancel_gen: first.cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Timeout,
            upload_offset: None,
            upload_url: None,
        },
        10,
        &mut out,
        |_| unreachable!(),
    );
    assert_eq!(out.send.len(), 1);
    let live = out.send[0].cancel_gen;
    poll.on_outcome(
        HostOutcome {
            req_id: first.req_id,
            cancel_gen: first.cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: HostResult::Http {
                status: 200,
                body: Vec::new(),
                etag: None,
            },
            upload_offset: None,
            upload_url: None,
        },
        11,
        &mut out,
        |_| unreachable!(),
    );
    assert_eq!(out.send[0].cancel_gen, live);
    assert_eq!(poll.fetch_base_url(), CURSOR1);
}

#[test]
fn session_reset_clears_the_cursor_and_aborts_inflight() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    out.clear();
    poll.reset_session(&mut out);
    assert_eq!(out.abort.len(), 1);
    assert_eq!(poll.fetch_base_url(), "");
    poll.set_session_live(true, 2, &mut out);
    poll.restore_url(CURSOR1, 2, &mut out).unwrap();
    assert_eq!(out.send.last().unwrap().url, CURSOR1);
    assert_eq!(
        poll.restore_url(CURSOR2, 3, &mut out),
        Err(crate::PollError::Busy)
    );
}
