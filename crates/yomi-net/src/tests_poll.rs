use alloc::vec::Vec;

use crate::{
    HostOutcome, HostResult, LongPollMachine, PollConfig, PollEvent, PollOut, PollSplit,
    poll_url_ok,
};

fn ready(machine: &mut LongPollMachine, out: &mut PollOut) {
    machine
        .restore_url("https://poll.example/fetch?cursor=1")
        .unwrap();
    machine.set_session_live(true, 0, out);
    machine.set_online(true, 0, out);
    machine.start(0, out);
}

fn ok(out: &PollOut, body: Vec<u8>) -> HostOutcome {
    let send = out.send.last().expect("send");
    HostOutcome {
        req_id: send.req_id,
        cancel_gen: send.cancel_gen,
        result: HostResult::Http { status: 200, body },
    }
}

fn split(url: &str, events: usize, delay: u32) -> PollSplit {
    PollSplit {
        next_url: url.into(),
        events: (0..events)
            .map(|index| PollEvent {
                wire: (index as u64).to_le_bytes().to_vec(),
            })
            .collect(),
        fetch_timeout_ms: 30_000,
        next_delay_ms: delay,
    }
}

#[test]
fn hold_timeout_is_max_fetch_or_poll_plus_slack_and_may_exceed_120s() {
    let config = PollConfig::DEFAULT;
    assert_eq!(config.hold_timeout_ms(0), 45_000);
    assert_eq!(config.hold_timeout_ms(999), 45_000);
    assert_eq!(config.hold_timeout_ms(1_000), 45_000);
    assert_eq!(config.hold_timeout_ms(60_000), 75_000);
    assert_eq!(config.hold_timeout_ms(200_000), 215_000);
    assert!(config.hold_timeout_ms(200_000) > 120_000);
}

#[test]
fn url_boundary_rejects_empty_relative_and_over_cap() {
    assert!(poll_url_ok("https://poll.example/a", 2_048));
    assert!(poll_url_ok("http://poll.example/a", 2_048));
    assert!(!poll_url_ok("", 2_048));
    assert!(!poll_url_ok("/fetch", 2_048));
    assert!(!poll_url_ok("ftp://poll.example/a", 2_048));
    assert!(!poll_url_ok("https://user:secret@poll.example/a", 2_048));
    let mut long = alloc::string::String::from("https://poll.example/");
    long.push_str(&"a".repeat(2_048));
    assert!(!poll_url_ok(&long, 2_048));
}

#[test]
fn success_rotates_url_only_after_flush_commit() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    assert_eq!(out.send[0].url, "https://poll.example/fetch?cursor=1");
    assert_eq!(out.send[0].timeout_ms, 45_000);
    machine.on_outcome(ok(&out, b"{}".to_vec()), 1, &mut out);
    let body = machine.take_body().unwrap();
    assert_eq!(body, b"{}");
    let ingest = machine
        .accept_split(split("https://poll.example/fetch?cursor=2", 1, 0), 1)
        .unwrap();
    assert!(!ingest.flush);
    assert_eq!(
        machine.fetch_base_url(),
        "https://poll.example/fetch?cursor=1"
    );
    machine.start(1, &mut out);
    let flush = machine.begin_flush(1);
    assert_eq!(flush.events.len(), 1);
    assert_eq!(
        flush.url.as_deref(),
        Some("https://poll.example/fetch?cursor=2")
    );
    machine.finish_flush(1, &mut out);
    assert_eq!(
        machine.fetch_base_url(),
        "https://poll.example/fetch?cursor=2"
    );
}

#[test]
fn failed_flush_does_not_advance_the_cursor() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    machine.on_outcome(ok(&out, Vec::new()), 1, &mut out);
    machine.take_body();
    machine
        .accept_split(split("https://poll.example/fetch?cursor=2", 1, 0), 1)
        .unwrap();
    let flush = machine.begin_flush(1);
    assert_eq!(flush.events.len(), 1);
    machine.abort_flush();
    assert_eq!(
        machine.fetch_base_url(),
        "https://poll.example/fetch?cursor=1"
    );
    assert_eq!(machine.queued(), 1);
}

#[test]
fn first_timeout_retries_immediately_and_second_parks() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    let first = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: first.req_id,
            cancel_gen: first.cancel_gen,
            result: HostResult::Timeout,
        },
        10,
        &mut out,
    );
    assert_eq!(out.send.len(), 1);
    assert!(!machine.parked());
    let second = out.send[0].clone();
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: second.req_id,
            cancel_gen: second.cancel_gen,
            result: HostResult::Timeout,
        },
        20,
        &mut out,
    );
    assert!(out.send.is_empty());
    assert!(machine.parked());
    assert!(machine.next_due_ms().is_none());
    machine.resume(21, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn silent_host_expires_the_hold_deadline() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    let due = machine.next_due_ms().unwrap();
    assert_eq!(due, 45_000);
    out.clear();
    machine.tick(44_999, &mut out);
    assert!(out.abort.is_empty());
    machine.tick(45_000, &mut out);
    assert_eq!(out.abort.len(), 1);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn non_2xx_and_transport_back_off_from_1s_to_30s() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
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
            }
        };
        machine.on_outcome(
            HostOutcome {
                req_id: send.req_id,
                cancel_gen: send.cancel_gen,
                result,
            },
            now,
            &mut out,
        );
        assert_eq!(machine.next_due_ms(), Some(now + delay));
        now += delay;
        machine.tick(now, &mut out);
        assert_eq!(out.send.len(), 1);
    }
}

#[test]
fn five_hundred_events_fill_one_batch_and_empty_queue_has_no_idle_timer() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    assert_eq!(machine.next_due_ms(), Some(45_000));
    machine.on_outcome(ok(&out, Vec::new()), 1, &mut out);
    machine.take_body();
    let ingest = machine
        .accept_split(split("https://poll.example/fetch?cursor=2", 500, 0), 1)
        .unwrap();
    assert!(ingest.leftover.is_empty());
    assert!(ingest.flush);
    assert!(machine.should_flush(1));
    let flush = machine.begin_flush(1);
    assert_eq!(flush.events.len(), 500);
    machine.finish_flush(1, &mut out);
    assert_eq!(machine.queued(), 0);
}

#[test]
fn response_over_five_hundred_keeps_leftover_and_holds_the_cursor() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    machine.on_outcome(ok(&out, Vec::new()), 1, &mut out);
    machine.take_body();
    let ingest = machine
        .accept_split(split("https://poll.example/fetch?cursor=9", 501, 0), 1)
        .unwrap();
    assert_eq!(ingest.leftover.len(), 1);
    assert!(ingest.flush);
    let first = machine.begin_flush(1);
    assert_eq!(first.events.len(), 500);
    assert!(first.url.is_none());
    machine.finish_flush(1, &mut out);
    assert_eq!(
        machine.fetch_base_url(),
        "https://poll.example/fetch?cursor=1"
    );
    let rest = machine.queue_events(ingest.leftover, 1);
    assert!(rest.leftover.is_empty());
    let second = machine.begin_flush(1);
    assert_eq!(second.events.len(), 1);
    assert_eq!(
        second.url.as_deref(),
        Some("https://poll.example/fetch?cursor=9")
    );
}

#[test]
fn stale_cancel_gen_is_dropped() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    let send = out.send[0].clone();
    machine.set_online(false, 1, &mut out);
    out.clear();
    machine.on_outcome(
        HostOutcome {
            req_id: send.req_id,
            cancel_gen: send.cancel_gen,
            result: HostResult::Http {
                status: 200,
                body: Vec::new(),
            },
        },
        2,
        &mut out,
    );
    assert!(machine.take_body().is_none());
}

#[test]
fn session_reset_drops_queue_and_aborts_inflight() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    machine.on_outcome(ok(&out, Vec::new()), 1, &mut out);
    machine.take_body();
    machine
        .accept_split(split("https://poll.example/fetch?cursor=2", 3, 0), 1)
        .unwrap();
    machine.start(1, &mut out);
    out.clear();
    machine.reset_session(&mut out);
    assert_eq!(machine.queued(), 0);
    assert_eq!(out.abort.len(), 1);
    assert_eq!(
        machine.fetch_base_url(),
        "https://poll.example/fetch?cursor=1"
    );
}
