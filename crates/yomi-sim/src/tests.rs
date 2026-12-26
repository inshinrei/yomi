use crate::{
    Answer, Cap, ClockPort, Fail, Fault, MAX_INFLIGHT, MAX_STORE, MAX_TABS, NetFault, NetPort,
    RngPort, Sim, StorePort,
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
    assert_eq!(
        sim.commit(tab, MAX_STORE as u64, 1),
        Err(Fail::Full(Cap::Store))
    );
    sim.commit(tab, 0, 2).unwrap();
    assert_eq!(sim.get(0), Some(2));

    let mut sim = Sim::new(1);
    let mut reqs = Vec::new();
    for body in 0..MAX_INFLIGHT as u64 {
        reqs.push(sim.submit(body).unwrap());
    }
    assert_eq!(sim.submit(1), Err(Fail::Full(Cap::Inflight)));
    for req in reqs {
        sim.inject(req, NetFault::Duplicate).unwrap();
    }
    assert_eq!(sim.drain(), Err(Fail::Full(Cap::Queue)));

    let mut sim = Sim::new(1);
    sim.advance(1).unwrap();
    assert_eq!(sim.advance(u64::MAX), Err(Fail::Clock));
    assert_eq!(sim.clock(), 1);
}
