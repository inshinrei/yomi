use alloc::vec;
use alloc::vec::Vec;

use crate::tests_stream::{KEY, Rig, connect_gen, delivered, last_catch_up, last_resync};
use crate::{GAP_FRAME_CAP, StreamCmd, StreamKind, StreamSync};

#[test]
fn resync_has_deadline_failure_backoff_and_ignores_paused_reply() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.out.clear();
    rig.frame(1, 1);
    for seq in 3..=(GAP_FRAME_CAP as u64 + 3) {
        rig.frame(seq, seq);
    }
    let StreamSync::Resync { catch_gen, .. } = last_resync(&rig.out) else {
        panic!("resync");
    };
    assert_eq!(
        rig.machine.next_due_ms(),
        Some(15_000 + GAP_FRAME_CAP as u64 + 3)
    );
    rig.machine.set_online(false, 400, &mut rig.out);
    rig.out.clear();
    rig.machine.on_resync(catch_gen, KEY, 20, 400, &mut rig.out);
    assert!(rig.out.deliver.is_empty());
    rig.machine.set_online(true, 401, &mut rig.out);
    rig.cancel = connect_gen(&rig.out);
    rig.out.clear();
    rig.machine.on_connected(rig.cancel, 401, &mut rig.out);
    assert!(matches!(last_resync(&rig.out), StreamSync::Resync { .. }));
    let StreamSync::Resync {
        catch_gen: live, ..
    } = last_resync(&rig.out)
    else {
        panic!("resync");
    };
    rig.machine.on_resync_failed(live, KEY, 402, &mut rig.out);
    assert_eq!(rig.machine.next_due_ms(), Some(1_402));
}

#[test]
fn frames_during_resync_are_buffered_then_trimmed_to_checkpoint() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.out.clear();
    rig.frame(1, 1);
    for seq in 3..=(GAP_FRAME_CAP as u64 + 3) {
        rig.frame(seq, seq);
    }
    let StreamSync::Resync { catch_gen, .. } = last_resync(&rig.out) else {
        panic!("resync");
    };
    rig.out.clear();
    rig.frame(18, 400);
    rig.frame(22, 401);
    rig.frame(21, 402);
    assert!(rig.out.deliver.is_empty());
    rig.machine.on_resync(catch_gen, KEY, 20, 403, &mut rig.out);
    assert_eq!(delivered(&rig.out), [21, 22]);
}

#[test]
fn connect_open_ended_catch_up_holds_live_frames_until_reply() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.out.clear();
    for seq in 1..=10 {
        rig.frame(seq, seq);
    }
    rig.machine.set_online(false, 11, &mut rig.out);
    rig.machine.set_online(true, 12, &mut rig.out);
    rig.cancel = connect_gen(&rig.out);
    rig.out.clear();
    rig.machine.on_connected(rig.cancel, 12, &mut rig.out);
    let StreamSync::CatchUp {
        catch_gen, to_seq, ..
    } = last_catch_up(&rig.out)
    else {
        panic!("catch-up");
    };
    assert!(to_seq.is_none());
    rig.frame(13, 13);
    assert!(rig.out.deliver.is_empty());
    rig.machine.on_catch_up(
        catch_gen,
        KEY,
        vec![(11, b"11".to_vec()), (12, b"12".to_vec())],
        14,
        &mut rig.out,
    );
    assert_eq!(delivered(&rig.out), [11, 12, 13]);
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            from_seq: 14,
            to_seq: None,
            ..
        }
    ));
}

#[test]
fn open_ended_catch_up_pages_until_an_empty_reply() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.out.clear();
    for seq in 1..=10 {
        rig.frame(seq, seq);
    }
    rig.machine.set_online(false, 11, &mut rig.out);
    rig.machine.set_online(true, 12, &mut rig.out);
    rig.cancel = connect_gen(&rig.out);
    rig.out.clear();
    rig.machine.on_connected(rig.cancel, 12, &mut rig.out);
    let StreamSync::CatchUp {
        catch_gen: first, ..
    } = last_catch_up(&rig.out)
    else {
        panic!("catch-up");
    };
    rig.out.clear();
    rig.machine.on_catch_up(
        first,
        KEY,
        vec![(11, b"11".to_vec()), (12, b"12".to_vec())],
        13,
        &mut rig.out,
    );
    assert_eq!(delivered(&rig.out), [11, 12]);
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            from_seq: 13,
            to_seq: None,
            ..
        }
    ));
    let StreamSync::CatchUp {
        catch_gen: second, ..
    } = last_catch_up(&rig.out)
    else {
        panic!("catch-up");
    };
    rig.out.clear();
    rig.machine.on_catch_up(
        second,
        KEY,
        vec![(13, b"13".to_vec()), (14, b"14".to_vec())],
        14,
        &mut rig.out,
    );
    assert_eq!(delivered(&rig.out), [13, 14]);
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            from_seq: 15,
            to_seq: None,
            ..
        }
    ));
    let StreamSync::CatchUp {
        catch_gen: third, ..
    } = last_catch_up(&rig.out)
    else {
        panic!("catch-up");
    };
    rig.out.clear();
    rig.machine
        .on_catch_up(third, KEY, Vec::new(), 15, &mut rig.out);
    assert!(rig.out.sync.is_empty());
    rig.frame(15, 16);
    assert_eq!(delivered(&rig.out), [15]);
}

#[test]
fn overflow_during_resync_catches_up_after_the_checkpoint() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.out.clear();
    rig.frame(1, 1);
    for seq in 3..=(GAP_FRAME_CAP as u64 + 3) {
        rig.frame(seq, seq);
    }
    let StreamSync::Resync { catch_gen, .. } = last_resync(&rig.out) else {
        panic!("resync");
    };
    rig.out.clear();
    for seq in 22..=(GAP_FRAME_CAP as u64 + 22) {
        rig.frame(seq, 400);
    }
    rig.frame(400, 401);
    rig.machine.on_resync(catch_gen, KEY, 20, 402, &mut rig.out);
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            from_seq: 21,
            to_seq: None,
            ..
        }
    ));
}

#[test]
fn empty_open_ended_catch_up_means_the_stream_is_current() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    for seq in 1..=10 {
        rig.frame(seq, seq);
    }
    rig.machine.set_online(false, 11, &mut rig.out);
    rig.machine.set_online(true, 12, &mut rig.out);
    rig.cancel = connect_gen(&rig.out);
    rig.out.clear();
    rig.machine.on_connected(rig.cancel, 12, &mut rig.out);
    let StreamSync::CatchUp { catch_gen, .. } = last_catch_up(&rig.out) else {
        panic!("catch-up");
    };
    rig.out.clear();
    rig.machine
        .on_catch_up(catch_gen, KEY, Vec::new(), 12, &mut rig.out);
    assert!(rig.out.sync.is_empty());
    rig.frame(11, 13);
    assert_eq!(delivered(&rig.out), [11]);
}

#[test]
fn restore_on_a_live_stream_resyncs_from_the_restored_seq() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.out.clear();
    rig.frame(1, 1);
    rig.out.clear();
    rig.machine
        .restore_applied(KEY, 0, 2, &mut rig.out)
        .unwrap();
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            from_seq: 1,
            to_seq: None,
            ..
        }
    ));
}

#[test]
fn shared_gap_budget_overflows_across_streams() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.machine
        .add_stream(crate::StreamKey(2), None, 0, &mut rig.out)
        .unwrap();
    rig.out.clear();
    rig.frame(1, 1);
    rig.machine.on_frame(
        rig.cancel,
        crate::StreamKey(2),
        1,
        b"a".to_vec(),
        1,
        &mut rig.out,
    );
    for seq in 3..(3 + (GAP_FRAME_CAP as u64 / 2)) {
        rig.frame(seq, seq);
    }
    for seq in 3..=(3 + (GAP_FRAME_CAP as u64 / 2)) {
        rig.machine.on_frame(
            rig.cancel,
            crate::StreamKey(2),
            seq,
            b"b".to_vec(),
            seq,
            &mut rig.out,
        );
    }
    assert!(
        rig.out
            .sync
            .iter()
            .any(|sync| matches!(sync, StreamSync::Resync { .. }))
    );
}

#[test]
fn changing_url_while_connected_closes_and_reconnects() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    let live = rig.cancel;
    rig.out.clear();
    rig.machine
        .set_url("https://stream.example/sse2", 1, &mut rig.out)
        .unwrap();
    assert!(matches!(
        rig.out.cmd[0],
        StreamCmd::Close { cancel_gen } if cancel_gen == live
    ));
    assert!(matches!(
        rig.out.cmd[1],
        StreamCmd::Connect { ref url, .. } if url.as_str() == "https://stream.example/sse2"
    ));
}

#[test]
fn accept_then_immediate_close_keeps_increasing_backoff() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.ready();
    rig.machine.on_connected(rig.cancel, 0, &mut rig.out);
    rig.out.clear();
    rig.machine.on_closed(rig.cancel, 1, &mut rig.out);
    assert_eq!(rig.machine.next_due_ms(), Some(1_001));
    rig.machine.tick(1_001, &mut rig.out);
    rig.cancel = connect_gen(&rig.out);
    rig.machine.on_connected(rig.cancel, 1_001, &mut rig.out);
    rig.out.clear();
    rig.machine.on_closed(rig.cancel, 1_002, &mut rig.out);
    assert_eq!(rig.machine.next_due_ms(), Some(3_002));
    rig.machine.tick(3_002, &mut rig.out);
    rig.cancel = connect_gen(&rig.out);
    rig.machine.on_connected(rig.cancel, 3_002, &mut rig.out);
    rig.machine.on_keepalive(rig.cancel, 3_003);
    rig.out.clear();
    rig.machine.on_closed(rig.cancel, 3_004, &mut rig.out);
    assert_eq!(rig.machine.next_due_ms(), Some(4_004));
}

#[test]
fn sync_deadlines_are_ignored_while_backing_off_or_connecting() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.out.clear();
    for seq in 1..=10 {
        rig.frame(seq, seq);
    }
    rig.frame(12, 12);
    assert!(!rig.out.sync.is_empty());
    rig.machine.on_closed(rig.cancel, 12, &mut rig.out);
    assert_eq!(rig.machine.next_due_ms(), Some(1_012));
    rig.out.clear();
    rig.machine.tick(1_012, &mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Connect { .. }));
    assert_eq!(rig.machine.next_due_ms(), Some(11_012));
}

#[test]
fn open_ended_catch_up_parks_when_a_reply_makes_no_progress() {
    let mut stale = Rig::new(StreamKind::Sse);
    stale.open();
    for seq in 1..=10 {
        stale.frame(seq, seq);
    }
    stale.machine.set_online(false, 11, &mut stale.out);
    stale.machine.set_online(true, 12, &mut stale.out);
    stale.cancel = connect_gen(&stale.out);
    stale.out.clear();
    stale.machine.on_connected(stale.cancel, 12, &mut stale.out);
    let StreamSync::CatchUp {
        catch_gen: stale_gen,
        ..
    } = last_catch_up(&stale.out)
    else {
        panic!("catch-up");
    };
    stale.out.clear();
    stale
        .machine
        .on_catch_up(stale_gen, KEY, vec![(1, b"1".to_vec())], 13, &mut stale.out);
    assert!(stale.out.deliver.is_empty());
    assert!(stale.out.sync.is_empty());
    assert_eq!(stale.machine.next_due_ms(), Some(1_013));

    let mut ahead = Rig::new(StreamKind::Sse);
    ahead.open();
    for seq in 1..=10 {
        ahead.frame(seq, seq);
    }
    ahead.machine.set_online(false, 11, &mut ahead.out);
    ahead.machine.set_online(true, 12, &mut ahead.out);
    ahead.cancel = connect_gen(&ahead.out);
    ahead.out.clear();
    ahead.machine.on_connected(ahead.cancel, 12, &mut ahead.out);
    let StreamSync::CatchUp {
        catch_gen: ahead_gen,
        ..
    } = last_catch_up(&ahead.out)
    else {
        panic!("catch-up");
    };
    ahead.out.clear();
    ahead.machine.on_catch_up(
        ahead_gen,
        KEY,
        vec![(99, b"99".to_vec())],
        13,
        &mut ahead.out,
    );
    assert!(ahead.out.deliver.is_empty());
    assert!(ahead.out.sync.is_empty());
    assert_eq!(ahead.machine.next_due_ms(), Some(1_013));
}

#[test]
fn shared_overflow_resyncs_the_largest_holder_and_keeps_the_new_frame() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    let other = crate::StreamKey(2);
    rig.machine
        .add_stream(other, None, 0, &mut rig.out)
        .unwrap();
    rig.out.clear();
    rig.frame(1, 1);
    rig.machine
        .on_frame(rig.cancel, other, 1, b"a".to_vec(), 1, &mut rig.out);
    rig.out.clear();
    for seq in 3..=(GAP_FRAME_CAP as u64 + 2) {
        rig.frame(seq, seq);
    }
    rig.machine
        .on_frame(rig.cancel, other, 3, b"b".to_vec(), 300, &mut rig.out);
    assert!(rig.out.sync.iter().any(|sync| matches!(
        sync,
        StreamSync::Resync { stream, .. } if *stream == KEY
    )));
    assert!(!rig.out.sync.iter().any(|sync| matches!(
        sync,
        StreamSync::Resync { stream, .. } if *stream == other
    )));
    let StreamSync::Resync { catch_gen, .. } = last_resync(&rig.out) else {
        panic!("resync");
    };
    rig.out.clear();
    rig.machine.on_resync(catch_gen, KEY, 1, 301, &mut rig.out);
    let StreamSync::CatchUp {
        catch_gen: open, ..
    } = last_catch_up(&rig.out)
    else {
        panic!("catch-up");
    };
    rig.machine
        .on_catch_up(open, KEY, vec![(2, b"2".to_vec())], 302, &mut rig.out);
    rig.machine.on_catch_up(
        match last_catch_up(&rig.out) {
            StreamSync::CatchUp { catch_gen, .. } => catch_gen,
            StreamSync::Resync { .. } => panic!("catch-up"),
        },
        KEY,
        Vec::new(),
        303,
        &mut rig.out,
    );
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, other, 2, b"c".to_vec(), 304, &mut rig.out);
    assert_eq!(
        rig.out
            .deliver
            .iter()
            .filter(|frame| frame.stream == other)
            .map(|frame| frame.seq)
            .collect::<Vec<_>>(),
        [2, 3]
    );
}

#[test]
fn restore_unknown_stream_is_an_error() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    assert_eq!(
        rig.machine
            .restore_applied(crate::StreamKey(9), 0, 1, &mut rig.out),
        Err(crate::StreamError::Unknown)
    );
}
