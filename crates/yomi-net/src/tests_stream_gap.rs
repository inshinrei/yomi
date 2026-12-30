use alloc::vec;
use alloc::vec::Vec;

use crate::tests_stream::{KEY, Rig, delivered, last_catch_up};
use crate::{StreamFrame, StreamKind, StreamSync};

fn sse() -> Rig {
    Rig::new(StreamKind::Sse)
}

fn fill_to_ten(rig: &mut Rig) {
    rig.open();
    rig.out.clear();
    for seq in 1..=10 {
        rig.frame(seq, seq);
        rig.machine.ack_applied(KEY, seq);
    }
}

#[test]
fn gap_emits_catch_up_before_delivering_out_of_order_frame() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(12, 12);
    assert!(rig.out.deliver.is_empty());
    assert_eq!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            stream: KEY,
            from_seq: 11,
            to_seq: 11,
            catch_gen: match last_catch_up(&rig.out) {
                StreamSync::CatchUp { catch_gen, .. } => catch_gen,
                StreamSync::Resync { .. } => panic!("catch-up"),
            },
        }
    );
}

#[test]
fn catch_up_fills_gap_then_drains_buffered_frame() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(12, 12);
    let StreamSync::CatchUp { catch_gen, .. } = last_catch_up(&rig.out) else {
        panic!("catch-up");
    };
    rig.out.clear();
    rig.machine.on_catch_up(
        catch_gen,
        KEY,
        vec![StreamFrame {
            stream: KEY,
            seq: 11,
            bytes: 11u64.to_le_bytes().to_vec(),
        }],
        13,
        &mut rig.out,
    );
    assert_eq!(delivered(&rig.out), [11, 12]);
}

#[test]
fn partial_catch_up_requests_the_remainder() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(14, 12);
    let StreamSync::CatchUp {
        catch_gen,
        from_seq,
        to_seq,
        ..
    } = last_catch_up(&rig.out)
    else {
        panic!("catch-up");
    };
    assert_eq!((from_seq, to_seq), (11, 13));
    rig.out.clear();
    rig.machine.on_catch_up(
        catch_gen,
        KEY,
        vec![StreamFrame {
            stream: KEY,
            seq: 11,
            bytes: b"11".to_vec(),
        }],
        13,
        &mut rig.out,
    );
    assert_eq!(delivered(&rig.out), [11]);
    assert_eq!(
        match last_catch_up(&rig.out) {
            StreamSync::CatchUp {
                from_seq, to_seq, ..
            } => (from_seq, to_seq),
            StreamSync::Resync { .. } => panic!("catch-up"),
        },
        (12, 13)
    );
}

#[test]
fn stale_catch_up_reply_is_dropped() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(12, 12);
    let StreamSync::CatchUp { catch_gen, .. } = last_catch_up(&rig.out) else {
        panic!("catch-up");
    };
    rig.machine
        .on_catch_up_failed(catch_gen, KEY, 13, &mut rig.out);
    let due = rig.machine.next_due_ms().unwrap();
    rig.out.clear();
    rig.machine.tick(due, &mut rig.out);
    let StreamSync::CatchUp {
        catch_gen: live, ..
    } = last_catch_up(&rig.out)
    else {
        panic!("retry");
    };
    rig.out.clear();
    rig.machine.on_catch_up(
        catch_gen,
        KEY,
        vec![StreamFrame {
            stream: KEY,
            seq: 11,
            bytes: b"11".to_vec(),
        }],
        due,
        &mut rig.out,
    );
    assert!(rig.out.deliver.is_empty());
    rig.machine.on_catch_up(
        live,
        KEY,
        vec![StreamFrame {
            stream: KEY,
            seq: 11,
            bytes: b"11".to_vec(),
        }],
        due,
        &mut rig.out,
    );
    assert_eq!(delivered(&rig.out), [11, 12]);
}

#[test]
fn catch_up_failure_backs_off_before_retry() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(12, 12);
    let StreamSync::CatchUp { catch_gen, .. } = last_catch_up(&rig.out) else {
        panic!("catch-up");
    };
    rig.out.clear();
    rig.machine
        .on_catch_up_failed(catch_gen, KEY, 12, &mut rig.out);
    assert!(rig.out.sync.is_empty());
    assert_eq!(rig.machine.next_due_ms(), Some(1_012));
    rig.machine.tick(1_011, &mut rig.out);
    assert!(rig.out.sync.is_empty());
    rig.machine.tick(1_012, &mut rig.out);
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp { from_seq: 11, .. }
    ));
}

#[test]
fn lost_catch_up_reply_expires_and_retries() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(12, 12);
    assert_eq!(rig.machine.next_due_ms(), Some(15_012));
    rig.out.clear();
    rig.machine.tick(15_012, &mut rig.out);
    assert!(rig.out.sync.is_empty());
    let due = rig.machine.next_due_ms().unwrap();
    assert_eq!(due, 16_012);
    rig.machine.tick(due, &mut rig.out);
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp { from_seq: 11, .. }
    ));
}

#[test]
fn gap_overflow_drops_buffer_and_requests_resync() {
    let mut rig = Rig::with_config(
        StreamKind::Sse,
        crate::StreamConfig {
            gap_frames: 2,
            ..crate::StreamConfig::DEFAULT
        },
    );
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(12, 12);
    rig.frame(13, 13);
    rig.frame(14, 14);
    assert!(rig.out.deliver.is_empty());
    let StreamSync::Resync { catch_gen, stream } = *rig
        .out
        .sync
        .iter()
        .rev()
        .find(|sync| matches!(sync, StreamSync::Resync { .. }))
        .expect("resync")
    else {
        panic!("resync");
    };
    assert_eq!(stream, KEY);
    rig.out.clear();
    rig.machine.on_resync(catch_gen, KEY, 20, 15, &mut rig.out);
    rig.frame(21, 16);
    assert_eq!(delivered(&rig.out), [21]);
    assert_eq!(rig.machine.applied_seq(KEY), Some(20));
}

#[test]
fn gap_byte_cap_overflow_requests_resync() {
    let mut rig = Rig::with_config(
        StreamKind::Sse,
        crate::StreamConfig {
            gap_bytes: 4,
            ..crate::StreamConfig::DEFAULT
        },
    );
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, KEY, 12, b"12345".to_vec(), 12, &mut rig.out);
    assert!(
        rig.out
            .sync
            .iter()
            .any(|sync| matches!(sync, StreamSync::Resync { .. }))
    );
}

#[test]
fn seq_max_overflow_requests_resync() {
    let mut rig = sse();
    rig.open();
    rig.machine
        .restore_applied(KEY, u64::MAX, 1, &mut rig.out)
        .unwrap();
    rig.out.clear();
    rig.frame(1, 2);
    assert!(
        rig.out
            .sync
            .iter()
            .any(|sync| matches!(sync, StreamSync::Resync { stream, .. } if *stream == KEY))
    );
    assert!(rig.out.deliver.is_empty());
}

#[test]
fn restore_then_gap_catch_up_starts_after_applied_seq() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    rig.machine
        .restore_applied(KEY, 10, 1, &mut rig.out)
        .unwrap();
    rig.out.clear();
    rig.frame(12, 2);
    assert!(rig.out.deliver.is_empty());
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            from_seq: 11,
            to_seq: 11,
            ..
        }
    ));
}

#[test]
fn empty_catch_up_is_treated_as_failure() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(12, 12);
    let StreamSync::CatchUp { catch_gen, .. } = last_catch_up(&rig.out) else {
        panic!("catch-up");
    };
    rig.out.clear();
    rig.machine
        .on_catch_up(catch_gen, KEY, Vec::new(), 12, &mut rig.out);
    assert!(rig.out.deliver.is_empty());
    assert_eq!(rig.machine.next_due_ms(), Some(1_012));
}
