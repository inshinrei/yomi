use crate::tests_poll::{machine, ready};
use crate::{ApiHealth, PollOut};

#[test]
fn offline_pause_aborts_and_reconnect_resumes_immediately() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    poll.set_online(false, 1, &mut out);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert!(out.send.is_empty());
    assert!(poll.paused());
    out.clear();
    poll.set_online(true, 2, &mut out);
    assert_eq!(out.send.len(), 1);
    assert!(!poll.paused());
}

#[test]
fn hidden_and_unhealthy_are_independent_pause_reasons() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    out.clear();
    poll.set_visible(false, 1, &mut out);
    poll.set_health(ApiHealth::Unavailable, 1, &mut out);
    assert!(poll.paused());
    out.clear();
    poll.set_visible(true, 2, &mut out);
    assert!(out.send.is_empty());
    assert!(poll.paused());
    poll.set_health(ApiHealth::Available, 3, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn pause_during_backoff_resumes_immediately() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    let send = out.send[0].clone();
    out.clear();
    poll.on_outcome(
        crate::HostOutcome {
            req_id: send.req_id,
            cancel_gen: send.cancel_gen,
            retry_after_ms: None,
            auth: crate::AuthClass::NotAuth,
            result: crate::HostResult::Transport,
            upload_offset: None,
            upload_url: None,
        },
        0,
        &mut out,
        |_| unreachable!(),
    );
    assert_eq!(poll.next_due_ms(), Some(1_000));
    poll.set_online(false, 10, &mut out);
    assert!(poll.next_due_ms().is_none());
    out.clear();
    poll.set_online(true, 20, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn hidden_flush_does_not_write_until_visible() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    poll.on_outcome(
        crate::tests_poll::ok(&out, alloc::vec::Vec::new()),
        1,
        &mut out,
        |_| {
            Ok(crate::tests_poll::split(
                Some(crate::tests_poll::CURSOR2),
                1,
                0,
            ))
        },
    );
    poll.set_visible(false, 2, &mut out);
    assert!(poll.next_due_ms().is_none());
    let mut ran = false;
    poll.flush(20, &mut out, |_| {
        ran = true;
        Ok::<(), ()>(())
    })
    .unwrap();
    assert!(!ran);
    poll.set_visible(true, 21, &mut out);
    assert!(poll.next_due_ms().is_some());
    let mut seen = 0;
    let mut url = None;
    poll.flush(21, &mut out, |batch| {
        seen = batch.events().len();
        url = batch.cursor().map(alloc::string::String::from);
        Ok::<(), ()>(())
    })
    .unwrap();
    assert_eq!(seen, 1);
    assert_eq!(url.as_deref(), Some(crate::tests_poll::CURSOR2));
    assert_eq!(poll.fetch_base_url(), crate::tests_poll::CURSOR2);
}

#[test]
fn parked_loop_resumes_on_reconnect() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    for now in [10, 20] {
        let send = out.send.last().unwrap().clone();
        out.clear();
        poll.on_outcome(
            crate::HostOutcome {
                req_id: send.req_id,
                cancel_gen: send.cancel_gen,
                retry_after_ms: None,
                auth: crate::AuthClass::NotAuth,
                result: crate::HostResult::Timeout,
                upload_offset: None,
                upload_url: None,
            },
            now,
            &mut out,
            |_| unreachable!(),
        );
    }
    assert!(poll.parked());
    poll.set_online(false, 21, &mut out);
    out.clear();
    poll.set_online(true, 22, &mut out);
    assert!(!poll.parked());
    assert_eq!(out.send.len(), 1);
}
