use crate::{ApiHealth, LongPollMachine, PollOut};

fn ready(machine: &mut LongPollMachine, out: &mut PollOut) {
    machine
        .restore_url("https://poll.example/fetch?cursor=1")
        .unwrap();
    machine.set_session_live(true, 0, out);
    machine.set_online(true, 0, out);
    machine.start(0, out);
}

#[test]
fn offline_pause_aborts_and_reconnect_resumes_immediately() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    let cancel_gen = out.send[0].cancel_gen;
    out.clear();
    machine.set_online(false, 1, &mut out);
    assert_eq!(out.abort[0].cancel_gen, cancel_gen);
    assert!(out.send.is_empty());
    assert!(machine.paused());
    out.clear();
    machine.set_online(true, 2, &mut out);
    assert_eq!(out.send.len(), 1);
    assert!(!machine.paused());
}

#[test]
fn hidden_and_unhealthy_are_independent_pause_reasons() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    out.clear();
    machine.set_visible(false, 1, &mut out);
    machine.set_health(ApiHealth::Unavailable, 1, &mut out);
    assert!(machine.paused());
    out.clear();
    machine.set_visible(true, 2, &mut out);
    assert!(out.send.is_empty());
    assert!(machine.paused());
    machine.set_health(ApiHealth::Available, 3, &mut out);
    assert_eq!(out.send.len(), 1);
}

#[test]
fn parked_loop_resumes_on_reconnect() {
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    ready(&mut machine, &mut out);
    for now in [10, 20] {
        let send = out.send.last().unwrap().clone();
        out.clear();
        machine.on_outcome(
            crate::HostOutcome {
                req_id: send.req_id,
                cancel_gen: send.cancel_gen,
                result: crate::HostResult::Timeout,
            },
            now,
            &mut out,
        );
    }
    assert!(machine.parked());
    machine.set_online(false, 21, &mut out);
    out.clear();
    machine.set_online(true, 22, &mut out);
    assert!(!machine.parked());
    assert_eq!(out.send.len(), 1);
}
