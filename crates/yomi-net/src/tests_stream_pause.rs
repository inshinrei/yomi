use crate::tests_stream::{KEY, Rig, connect_gen, delivered, last_catch_up};
use crate::{ApiHealth, StreamCmd, StreamKind, StreamSync};

#[test]
fn offline_pause_closes_and_resume_reconnects_immediately() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.open();
    let live = rig.cancel;
    rig.out.clear();
    rig.machine.set_online(false, 1, &mut rig.out);
    assert!(matches!(
        rig.out.cmd[0],
        StreamCmd::Close { cancel_gen } if cancel_gen == live
    ));
    assert!(rig.machine.paused());
    assert!(rig.machine.next_due_ms().is_none());
    rig.out.clear();
    rig.machine.set_online(true, 2, &mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Connect { .. }));
    assert!(!rig.machine.paused());
}

#[test]
fn session_health_and_suspend_are_independent_pause_reasons() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.out.clear();
    rig.machine
        .set_health(ApiHealth::Unavailable, 1, &mut rig.out);
    rig.machine.set_paused(true, 1, &mut rig.out);
    assert!(rig.machine.paused());
    rig.out.clear();
    rig.machine
        .set_health(ApiHealth::Available, 2, &mut rig.out);
    assert!(rig.out.cmd.is_empty());
    rig.machine.set_paused(false, 3, &mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Connect { .. }));
}

#[test]
fn reset_session_drops_buffers_and_outstanding_catch_up() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.open();
    rig.out.clear();
    for seq in 1..=10 {
        rig.frame(seq, seq);
    }
    rig.frame(12, 12);
    assert!(!rig.out.sync.is_empty());
    rig.out.clear();
    rig.machine.reset_session(&mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Close { .. }));
    rig.machine.set_session_live(true, 13, &mut rig.out);
    rig.machine.add_stream(KEY, None, 13, &mut rig.out).unwrap();
    rig.cancel = connect_gen(&rig.out);
    rig.machine.on_connected(rig.cancel, 13, &mut rig.out);
    rig.out.clear();
    rig.frame(1, 14);
    assert_eq!(delivered(&rig.out), [1]);
}

#[test]
fn reconnect_issues_open_ended_catch_up_from_the_next_seq() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.open();
    rig.out.clear();
    for seq in 1..=10 {
        rig.frame(seq, seq);
    }
    rig.out.clear();
    rig.machine.set_online(false, 11, &mut rig.out);
    rig.machine.set_online(true, 12, &mut rig.out);
    rig.cancel = connect_gen(&rig.out);
    rig.out.clear();
    rig.machine.on_connected(rig.cancel, 12, &mut rig.out);
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            stream: KEY,
            from_seq: 11,
            to_seq: None,
            ..
        }
    ));
}
