use crate::{
    Answer, Cap, ClockPort, Fail, Fault, MAX_EVENTS, MAX_FAULTS, MAX_INFLIGHT, MAX_QUEUE,
    MAX_STORE, MAX_TABS, NetFault, NetPort, RngPort, Sim, StoragePort, TabId,
};

fn script(seed: u64) -> u64 {
    let mut sim = Sim::new(seed);
    let tab = sim.open_tab().unwrap();
    sim.take_lock(tab).unwrap();
    let value = sim.draw().unwrap();
    sim.advance(1).unwrap();
    sim.commit(tab, 1, value).unwrap();
    let req = sim.submit(value).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].req, req);
    assert_eq!(got[0].answer, Answer::Body(value));
    assert_eq!(sim.get(1), Some(value));
    sim.hash()
}

fn hold(sim: &mut Sim) -> crate::TabId {
    let tab = sim.open_tab().unwrap();
    sim.take_lock(tab).unwrap();
    tab
}

#[test]
fn one_seed_replays_one_hash() {
    let hash = script(11);
    assert_eq!(hash, script(11));
    assert_eq!(hash, script(11));
    assert_ne!(hash, script(12));
    let mut sim = Sim::new(0);
    assert_eq!(sim.clock(), 0);
    let mut other = Sim::new(0);
    assert_eq!(sim.draw().unwrap(), other.draw().unwrap());
    sim.advance(3).unwrap();
    assert_eq!(sim.clock(), 3);
}

#[test]
fn hundred_seed_smoke() {
    for seed in 0..100 {
        assert_eq!(script(seed), script(seed));
    }
}

#[test]
fn drop_never_delivers() {
    let mut sim = Sim::new(1);
    let kept = sim.submit(4).unwrap();
    let req = sim.submit(9).unwrap();
    sim.inject(req, NetFault::Drop).unwrap();
    sim.advance(50).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].req, kept);
    assert_eq!(got[0].answer, Answer::Body(4));
    assert_eq!(sim.faults(), &[Fault::Drop { req }]);
}

#[test]
fn delay_waits_for_the_clock() {
    let mut sim = Sim::new(1);
    let req = sim.submit(9).unwrap();
    sim.inject(req, NetFault::Delay(5)).unwrap();
    assert!(sim.drain().unwrap().is_empty());
    sim.advance(4).unwrap();
    assert!(sim.drain().unwrap().is_empty());
    sim.advance(1).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].req, req);
    assert_eq!(got[0].answer, Answer::Body(9));
    assert_eq!(sim.faults(), &[Fault::Delay { req, ticks: 5 }]);
}

#[test]
fn reorder_delivers_the_later_submit_first() {
    let mut sim = Sim::new(1);
    let first = sim.submit(1).unwrap();
    let later = sim.submit(2).unwrap();
    sim.inject(later, NetFault::Reorder).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].req, later);
    assert_eq!(got[0].answer, Answer::Body(2));
    assert_eq!(got[1].req, first);
    assert_eq!(got[1].answer, Answer::Body(1));
    assert_eq!(sim.faults(), &[Fault::Reorder { req: later }]);
}

#[test]
fn duplicate_delivers_twice() {
    let mut sim = Sim::new(1);
    let req = sim.submit(4).unwrap();
    sim.inject(req, NetFault::Duplicate).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].req, req);
    assert_eq!(got[1].req, req);
    assert_eq!(got[0].answer, Answer::Body(4));
    assert_eq!(got[1].answer, Answer::Body(4));
    assert_eq!(sim.faults(), &[Fault::Duplicate { req }]);
}

#[test]
fn retry_429_carries_the_asked_after() {
    let mut sim = Sim::new(1);
    let req = sim.submit(4).unwrap();
    sim.inject(req, NetFault::Retry429(7)).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].req, req);
    assert_eq!(got[0].answer, Answer::Retry429(7));
    assert_eq!(sim.faults(), &[Fault::Retry429 { req, after: 7 }]);
}

#[test]
fn crash_after_200_records_the_ack_and_skips_the_body() {
    let mut sim = Sim::new(1);
    let kept = sim.submit(4).unwrap();
    let req = sim.submit(9).unwrap();
    sim.inject(req, NetFault::CrashAfter200).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].req, kept);
    assert_eq!(got[0].answer, Answer::Body(4));
    assert_eq!(sim.ack(req), Some(9));
    assert_eq!(sim.ack(kept), None);
    assert_eq!(sim.faults(), &[Fault::CrashAfter200 { req, body: 9 }]);
}

#[test]
fn crash_at_commit_keeps_the_last_value() {
    let mut sim = Sim::new(1);
    let tab = hold(&mut sim);
    sim.commit(tab, 1, 10).unwrap();
    assert_eq!(sim.crash_commit(tab, 1, 99), Err(Fail::CrashAtCommit));
    assert_eq!(sim.get(1), Some(10));
    assert_eq!(sim.crash_commit(tab, 2, 5), Err(Fail::CrashAtCommit));
    assert_eq!(sim.get(2), None);
    assert_eq!(
        sim.faults(),
        &[
            Fault::CrashAtCommit {
                tab,
                key: 1,
                value: 99
            },
            Fault::CrashAtCommit {
                tab,
                key: 2,
                value: 5
            },
        ]
    );
}

#[test]
fn lock_refusal_and_opfs_busy_are_distinct() {
    let mut sim = Sim::new(1);
    let a = sim.open_tab().unwrap();
    let b = sim.open_tab().unwrap();
    sim.take_lock(a).unwrap();
    assert_eq!(sim.take_lock(b), Err(Fail::LockRefusal));
    assert_eq!(sim.commit(b, 4, 8), Err(Fail::LockRefusal));
    assert_eq!(sim.get(4), None);
    sim.release(a, 5).unwrap();
    assert_eq!(sim.commit(b, 4, 8), Err(Fail::OpfsBusy { until: 5 }));
    assert_eq!(sim.get(4), None);
    sim.advance(4).unwrap();
    assert_eq!(sim.commit(b, 4, 8), Err(Fail::OpfsBusy { until: 5 }));
    sim.advance(1).unwrap();
    sim.commit(b, 4, 8).unwrap();
    assert_eq!(sim.get(4), Some(8));
    assert_eq!(
        sim.faults(),
        &[
            Fault::LockRefusal { tab: b },
            Fault::LockRefusal { tab: b },
            Fault::OpfsBusy { tab: b, until: 5 },
            Fault::OpfsBusy { tab: b, until: 5 },
        ]
    );
}

#[test]
fn overflow_returns_full() {
    let mut sim = Sim::new(1);
    for _ in 0..MAX_TABS {
        sim.open_tab().unwrap();
    }
    assert_eq!(sim.open_tab(), Err(Fail::Full(Cap::Tabs)));

    let mut sim = Sim::new(1);
    let tab = hold(&mut sim);
    for key in 0..MAX_STORE as u64 {
        sim.commit(tab, key, 1).unwrap();
    }
    let before = sim.hash();
    assert_eq!(
        sim.commit(tab, MAX_STORE as u64, 1),
        Err(Fail::Full(Cap::Store))
    );
    assert_eq!(sim.hash(), before);
    sim.commit(tab, 0, 2).unwrap();
    assert_eq!(sim.get(0), Some(2));

    let mut sim = Sim::new(1);
    for body in 0..MAX_INFLIGHT as u64 {
        sim.submit(body).unwrap();
    }
    let before = sim.hash();
    assert_eq!(sim.submit(1), Err(Fail::Full(Cap::Inflight)));
    assert_eq!(sim.hash(), before);

    let mut sim = Sim::new(1);
    sim.advance(1).unwrap();
    let before = sim.hash();
    assert_eq!(sim.advance(u64::MAX), Err(Fail::Clock));
    assert_eq!(sim.clock(), 1);
    assert_eq!(sim.hash(), before);
}

#[test]
fn shorter_release_does_not_cut_the_opfs_window() {
    let mut sim = Sim::new(1);
    let a = hold(&mut sim);
    let b = sim.open_tab().unwrap();
    sim.release(a, 100).unwrap();
    sim.take_lock(b).unwrap();
    sim.release(b, 1).unwrap();
    sim.advance(1).unwrap();
    assert_eq!(sim.commit(a, 2, 2), Err(Fail::OpfsBusy { until: 100 }));
    assert_eq!(sim.get(2), None);
    sim.advance(99).unwrap();
    sim.commit(a, 2, 2).unwrap();
    assert_eq!(sim.get(2), Some(2));
}

#[test]
fn seventeen_duplicates_drain_in_two_batches() {
    let mut sim = Sim::new(1);
    let mut reqs = Vec::new();
    for body in 0..17 {
        let req = sim.submit(body).unwrap();
        sim.inject(req, NetFault::Duplicate).unwrap();
        reqs.push(req);
    }
    let first = sim.drain().unwrap();
    assert_eq!(first.len(), MAX_QUEUE);
    let second = sim.drain().unwrap();
    assert_eq!(second.len(), 2);
    assert_eq!(second[0].req, reqs[16]);
    assert_eq!(second[1].req, reqs[16]);
    assert!(sim.drain().unwrap().is_empty());
}

#[test]
fn drop_and_delay_change_the_hash() {
    let mut base = Sim::new(1);
    base.submit(5).unwrap();
    let before = base.hash();
    let mut delayed = Sim::new(1);
    let delayed_req = delayed.submit(5).unwrap();
    assert_eq!(delayed.hash(), before);
    delayed.inject(delayed_req, NetFault::Delay(9)).unwrap();
    let mut dropped = Sim::new(1);
    let dropped_req = dropped.submit(5).unwrap();
    dropped.inject(dropped_req, NetFault::Drop).unwrap();
    assert_ne!(delayed.hash(), before);
    assert_ne!(dropped.hash(), before);
    assert_ne!(delayed.hash(), dropped.hash());
}

#[test]
fn drop_frees_a_delayed_request_when_the_event_log_is_full() {
    let mut sim = Sim::new(1);
    let req = sim.submit(5).unwrap();
    sim.inject(req, NetFault::Delay(10)).unwrap();
    for _ in 1..MAX_EVENTS {
        sim.draw().unwrap();
    }
    let before = sim.hash();
    assert_eq!(sim.advance(10), Err(Fail::Full(Cap::Events)));
    assert_eq!(sim.clock(), 0);
    assert!(sim.drain().unwrap().is_empty());
    assert_eq!(sim.hash(), before);
    sim.inject(req, NetFault::Drop).unwrap();
    assert!(sim.drain().unwrap().is_empty());
    assert_ne!(sim.hash(), before);
    assert_eq!(sim.inject(req, NetFault::Drop), Err(Fail::UnknownReq));
}

#[test]
fn a_duplicate_does_not_split_across_one_event_slot() {
    let mut sim = Sim::new(1);
    let req = sim.submit(4).unwrap();
    sim.inject(req, NetFault::Duplicate).unwrap();
    for _ in 1..(MAX_EVENTS - 1) {
        sim.draw().unwrap();
    }
    let before = sim.hash();
    assert_eq!(sim.drain(), Err(Fail::Full(Cap::Events)));
    assert_eq!(sim.hash(), before);
    sim.inject(req, NetFault::Drop).unwrap();
    assert!(sim.drain().unwrap().is_empty());
}

#[test]
fn full_event_log_blocks_a_ready_drain() {
    let mut sim = Sim::new(1);
    let req = sim.submit(1).unwrap();
    for _ in 1..MAX_EVENTS {
        sim.draw().unwrap();
    }
    let before = sim.hash();
    assert_eq!(sim.drain(), Err(Fail::Full(Cap::Events)));
    assert_eq!(sim.draw(), Err(Fail::Full(Cap::Events)));
    assert_eq!(sim.hash(), before);
    sim.inject(req, NetFault::Drop).unwrap();
    assert!(sim.drain().unwrap().is_empty());
}

#[test]
fn full_fault_log_keeps_the_domain_error() {
    let mut sim = Sim::new(1);
    let a = hold(&mut sim);
    let b = sim.open_tab().unwrap();
    for _ in 0..MAX_FAULTS {
        assert_eq!(sim.take_lock(b), Err(Fail::LockRefusal));
    }
    let before = sim.hash();
    assert_eq!(sim.take_lock(b), Err(Fail::LockRefusal));
    assert_eq!(sim.faults().len(), MAX_FAULTS);
    assert_eq!(sim.hash(), before);
    assert_eq!(sim.crash_commit(a, 3, 9), Err(Fail::CrashAtCommit));
    assert_eq!(sim.get(3), None);
    assert_eq!(sim.faults().len(), MAX_FAULTS);
    let req = sim.submit(1).unwrap();
    let before = sim.hash();
    sim.inject(req, NetFault::Drop).unwrap();
    assert_eq!(sim.faults().len(), MAX_FAULTS);
    assert_ne!(sim.hash(), before);
    assert!(sim.drain().unwrap().is_empty());
    let kept = sim.submit(2).unwrap();
    let before = sim.hash();
    assert_eq!(
        sim.inject(kept, NetFault::Delay(1)),
        Err(Fail::Full(Cap::Faults))
    );
    assert_eq!(sim.hash(), before);
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].req, kept);
    assert_eq!(got[0].answer, Answer::Body(2));

    let mut sim = Sim::new(1);
    let a = hold(&mut sim);
    let b = sim.open_tab().unwrap();
    for _ in 0..MAX_FAULTS {
        assert_eq!(sim.take_lock(b), Err(Fail::LockRefusal));
    }
    sim.release(a, 4).unwrap();
    let before = sim.hash();
    assert_eq!(sim.commit(b, 1, 1), Err(Fail::OpfsBusy { until: 4 }));
    assert_eq!(sim.faults().len(), MAX_FAULTS);
    assert_eq!(sim.hash(), before);
    assert_eq!(sim.get(1), None);
}

#[test]
fn refused_calls_leave_the_hash() {
    let mut sim = Sim::new(1);
    let before = sim.hash();
    assert_eq!(sim.take_lock(TabId::new(3)), Err(Fail::UnknownTab));
    assert_eq!(sim.commit(TabId::new(0), 1, 1), Err(Fail::UnknownTab));
    assert_eq!(sim.release(TabId::new(0), 1), Err(Fail::UnknownTab));
    assert_eq!(sim.hash(), before);

    let a = hold(&mut sim);
    let b = sim.open_tab().unwrap();
    let before = sim.hash();
    assert_eq!(sim.release(b, 1), Err(Fail::NotHolder));
    assert_eq!(sim.hash(), before);
    sim.release(a, 0).unwrap();
    sim.commit(a, 1, 1).unwrap();
    assert_eq!(sim.get(1), Some(1));

    let mut sim = Sim::new(1);
    let req = sim.submit(4).unwrap();
    sim.inject(req, NetFault::Delay(3)).unwrap();
    let before = sim.hash();
    assert_eq!(sim.inject(req, NetFault::Reorder), Err(Fail::Faulted));
    assert_eq!(sim.hash(), before);
    sim.advance(3).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].answer, Answer::Body(4));
    let before = sim.hash();
    assert_eq!(sim.inject(req, NetFault::Drop), Err(Fail::UnknownReq));
    assert_eq!(sim.hash(), before);
}

#[test]
fn commit_without_a_lock_writes_when_nobody_holds_it() {
    let mut sim = Sim::new(1);
    let tab = sim.open_tab().unwrap();
    sim.commit(tab, 1, 4).unwrap();
    assert_eq!(sim.get(1), Some(4));
    assert_eq!(sim.crash_commit(tab, 1, 9), Err(Fail::CrashAtCommit));
    assert_eq!(sim.get(1), Some(4));
    assert_eq!(
        sim.faults(),
        &[Fault::CrashAtCommit {
            tab,
            key: 1,
            value: 9
        }]
    );
}

#[test]
fn a_duplicate_does_not_block_a_later_single() {
    let mut sim = Sim::new(1);
    let duplicated = sim.submit(4).unwrap();
    sim.inject(duplicated, NetFault::Duplicate).unwrap();
    let single = sim.submit(5).unwrap();
    for _ in 2..(MAX_EVENTS - 1) {
        sim.draw().unwrap();
    }
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].req, single);
    assert_eq!(got[0].answer, Answer::Body(5));
    assert_eq!(sim.drain(), Err(Fail::Full(Cap::Events)));
    sim.inject(duplicated, NetFault::Drop).unwrap();
    assert!(sim.drain().unwrap().is_empty());
}

#[test]
fn a_duplicate_does_not_block_a_later_single_in_the_queue() {
    let mut sim = Sim::new(1);
    for body in 0..15 {
        let req = sim.submit(body).unwrap();
        sim.inject(req, NetFault::Duplicate).unwrap();
    }
    let single = sim.submit(100).unwrap();
    let blocked = sim.submit(200).unwrap();
    sim.inject(blocked, NetFault::Duplicate).unwrap();
    let trailing = sim.submit(300).unwrap();
    let got = sim.drain().unwrap();
    assert_eq!(got.len(), MAX_QUEUE);
    assert_eq!(got[30].req, single);
    assert_eq!(got[31].req, trailing);
    assert!(got.iter().all(|delivery| delivery.req != blocked));
    let rest = sim.drain().unwrap();
    assert_eq!(rest.len(), 2);
    assert_eq!(rest[0].req, blocked);
    assert_eq!(rest[1].req, blocked);
}

#[test]
fn drop_frees_a_delayed_request_when_both_logs_are_full() {
    let mut sim = Sim::new(1);
    let _leader = hold(&mut sim);
    let other = sim.open_tab().unwrap();
    let req = sim.submit(5).unwrap();
    sim.inject(req, NetFault::Delay(10)).unwrap();
    for _ in 4..MAX_EVENTS {
        sim.draw().unwrap();
    }
    for _ in 1..MAX_FAULTS {
        assert_eq!(sim.take_lock(other), Err(Fail::LockRefusal));
    }
    assert_eq!(sim.faults().len(), MAX_FAULTS);
    let before = sim.hash();
    assert_eq!(sim.advance(10), Err(Fail::Full(Cap::Events)));
    assert_eq!(sim.clock(), 0);
    assert!(sim.drain().unwrap().is_empty());
    assert_eq!(sim.hash(), before);
    sim.inject(req, NetFault::Drop).unwrap();
    assert_eq!(sim.faults().len(), MAX_FAULTS);
    assert!(sim.drain().unwrap().is_empty());
    assert_ne!(sim.hash(), before);
    assert_eq!(sim.inject(req, NetFault::Drop), Err(Fail::UnknownReq));
}
