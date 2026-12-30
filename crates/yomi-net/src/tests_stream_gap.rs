use alloc::vec;
use alloc::vec::Vec;

use crate::tests_stream::{KEY, Rig, delivered, last_catch_up, last_resync};
use crate::{GAP_BYTE_CAP, GAP_FRAME_CAP, StreamKey, StreamKind, StreamSync};

fn sse() -> Rig {
    Rig::new(StreamKind::Sse)
}

fn fill_to_ten(rig: &mut Rig) {
    rig.open();
    rig.out.clear();
    for seq in 1..=10 {
        rig.frame(seq, seq);
    }
}

fn finish_open(rig: &mut Rig, now_ms: u64) {
    let StreamSync::CatchUp {
        catch_gen, to_seq, ..
    } = last_catch_up(&rig.out)
    else {
        panic!("catch-up");
    };
    assert!(to_seq.is_none());
    rig.machine
        .on_catch_up(catch_gen, KEY, Vec::new(), now_ms, &mut rig.out);
}

#[test]
fn gap_emits_catch_up_before_delivering_out_of_order_frame() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(12, 12);
    assert!(rig.out.deliver.is_empty());
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            stream: KEY,
            from_seq: 11,
            to_seq: Some(11),
            ..
        }
    ));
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
        vec![(11, 11u64.to_le_bytes().to_vec())],
        13,
        &mut rig.out,
    );
    assert_eq!(delivered(&rig.out), [11, 12]);
}

#[test]
fn unordered_catch_up_reply_is_applied_in_seq_order() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.frame(13, 12);
    let StreamSync::CatchUp { catch_gen, .. } = last_catch_up(&rig.out) else {
        panic!("catch-up");
    };
    rig.out.clear();
    rig.machine.on_catch_up(
        catch_gen,
        KEY,
        vec![(12, b"12".to_vec()), (11, b"11".to_vec())],
        13,
        &mut rig.out,
    );
    assert_eq!(delivered(&rig.out), [11, 12, 13]);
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
    assert_eq!((from_seq, to_seq), (11, Some(13)));
    rig.out.clear();
    rig.machine
        .on_catch_up(catch_gen, KEY, vec![(11, b"11".to_vec())], 13, &mut rig.out);
    assert_eq!(delivered(&rig.out), [11]);
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            from_seq: 12,
            to_seq: Some(13),
            ..
        }
    ));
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
        vec![(11, b"11".to_vec())],
        due,
        &mut rig.out,
    );
    assert!(rig.out.deliver.is_empty());
    rig.machine
        .on_catch_up(live, KEY, vec![(11, b"11".to_vec())], due, &mut rig.out);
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
    let mut rig = sse();
    rig.open();
    rig.out.clear();
    rig.frame(1, 1);
    rig.out.clear();
    for seq in 3..=(GAP_FRAME_CAP as u64 + 2) {
        rig.frame(seq, seq);
    }
    rig.frame(GAP_FRAME_CAP as u64 + 3, 300);
    assert!(rig.out.deliver.is_empty());
    let StreamSync::Resync { catch_gen, stream } = last_resync(&rig.out) else {
        panic!("resync");
    };
    assert_eq!(stream, KEY);
    rig.out.clear();
    rig.machine.on_resync(catch_gen, KEY, 20, 301, &mut rig.out);
    let StreamSync::CatchUp {
        catch_gen: open, ..
    } = last_catch_up(&rig.out)
    else {
        panic!("catch-up");
    };
    rig.machine
        .on_catch_up(open, KEY, Vec::new(), 301, &mut rig.out);
    rig.out.clear();
    rig.frame(21, 302);
    assert_eq!(delivered(&rig.out), [21]);
}

#[test]
fn gap_byte_cap_overflow_requests_resync() {
    let mut rig = sse();
    fill_to_ten(&mut rig);
    rig.out.clear();
    rig.machine.on_frame(
        rig.cancel,
        KEY,
        12,
        vec![0; GAP_BYTE_CAP + 1],
        12,
        &mut rig.out,
    );
    assert!(
        rig.out
            .sync
            .iter()
            .any(|sync| matches!(sync, StreamSync::Resync { .. }))
    );
}

#[test]
fn byte_overflow_resyncs_the_byte_hog_and_keeps_the_other_frames() {
    let mut rig = sse();
    rig.open();
    let small = StreamKey(2);
    let incoming = StreamKey(3);
    rig.machine
        .add_stream(small, None, 0, &mut rig.out)
        .unwrap();
    rig.machine
        .add_stream(incoming, None, 0, &mut rig.out)
        .unwrap();
    rig.out.clear();
    rig.frame(1, 1);
    rig.machine
        .on_frame(rig.cancel, small, 1, b"a".to_vec(), 1, &mut rig.out);
    rig.machine
        .on_frame(rig.cancel, incoming, 1, b"a".to_vec(), 1, &mut rig.out);
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, KEY, 3, vec![0; 250 * 1024], 2, &mut rig.out);
    for seq in 3..=5 {
        rig.machine
            .on_frame(rig.cancel, small, seq, b"x".to_vec(), seq, &mut rig.out);
    }
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, incoming, 3, vec![0; 8 * 1024], 6, &mut rig.out);
    assert!(rig.out.sync.iter().any(|sync| matches!(
        sync,
        StreamSync::Resync { stream, .. } if *stream == KEY
    )));
    assert!(!rig.out.sync.iter().any(|sync| matches!(
        sync,
        StreamSync::Resync { stream, .. } if *stream == small || *stream == incoming
    )));
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, small, 2, b"b".to_vec(), 7, &mut rig.out);
    assert_eq!(
        rig.out
            .deliver
            .iter()
            .filter(|frame| frame.stream == small)
            .map(|frame| frame.seq)
            .collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, incoming, 2, b"b".to_vec(), 8, &mut rig.out);
    assert_eq!(
        rig.out
            .deliver
            .iter()
            .filter(|frame| frame.stream == incoming)
            .map(|frame| frame.seq)
            .collect::<Vec<_>>(),
        [2, 3]
    );
}

#[test]
fn frame_overflow_resyncs_the_frame_hog_and_keeps_the_other_frames() {
    let mut rig = sse();
    rig.open();
    let small = StreamKey(2);
    let incoming = StreamKey(3);
    rig.machine
        .add_stream(small, None, 0, &mut rig.out)
        .unwrap();
    rig.machine
        .add_stream(incoming, None, 0, &mut rig.out)
        .unwrap();
    rig.out.clear();
    rig.frame(1, 1);
    rig.machine
        .on_frame(rig.cancel, small, 1, b"a".to_vec(), 1, &mut rig.out);
    rig.machine
        .on_frame(rig.cancel, incoming, 1, b"a".to_vec(), 1, &mut rig.out);
    rig.out.clear();
    for seq in 3..=(GAP_FRAME_CAP as u64 - 4) {
        rig.frame(seq, seq);
    }
    for seq in 3..=8 {
        rig.machine
            .on_frame(rig.cancel, small, seq, b"x".to_vec(), seq, &mut rig.out);
    }
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, incoming, 3, b"c".to_vec(), 300, &mut rig.out);
    assert!(rig.out.sync.iter().any(|sync| matches!(
        sync,
        StreamSync::Resync { stream, .. } if *stream == KEY
    )));
    assert!(!rig.out.sync.iter().any(|sync| matches!(
        sync,
        StreamSync::Resync { stream, .. } if *stream == small || *stream == incoming
    )));
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, small, 2, b"b".to_vec(), 301, &mut rig.out);
    assert_eq!(
        rig.out
            .deliver
            .iter()
            .filter(|frame| frame.stream == small)
            .map(|frame| frame.seq)
            .collect::<Vec<_>>(),
        [2, 3, 4, 5, 6, 7, 8]
    );
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, incoming, 2, b"b".to_vec(), 302, &mut rig.out);
    assert_eq!(
        rig.out
            .deliver
            .iter()
            .filter(|frame| frame.stream == incoming)
            .map(|frame| frame.seq)
            .collect::<Vec<_>>(),
        [2, 3]
    );
}

#[test]
fn seq_max_overflow_requests_resync() {
    let mut rig = sse();
    rig.open();
    let other = crate::StreamKey(2);
    rig.machine
        .add_stream(other, None, 0, &mut rig.out)
        .unwrap();
    rig.machine
        .on_frame(rig.cancel, other, 1, b"a".to_vec(), 1, &mut rig.out);
    rig.machine
        .on_frame(rig.cancel, other, 3, b"c".to_vec(), 1, &mut rig.out);
    rig.machine
        .restore_applied(KEY, u64::MAX, 1, &mut rig.out)
        .unwrap();
    finish_open_if_any(&mut rig, 1);
    rig.out.clear();
    rig.frame(1, 2);
    assert!(
        rig.out
            .sync
            .iter()
            .any(|sync| matches!(sync, StreamSync::Resync { stream, .. } if *stream == KEY))
    );
    assert!(
        !rig.out
            .sync
            .iter()
            .any(|sync| matches!(sync, StreamSync::Resync { stream, .. } if *stream == other))
    );
    assert!(rig.out.deliver.is_empty());
    rig.out.clear();
    rig.machine
        .on_frame(rig.cancel, other, 2, b"b".to_vec(), 3, &mut rig.out);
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

fn finish_open_if_any(rig: &mut Rig, now_ms: u64) {
    if rig
        .out
        .sync
        .iter()
        .any(|sync| matches!(sync, StreamSync::CatchUp { to_seq: None, .. }))
    {
        finish_open(rig, now_ms);
    }
}

#[test]
fn restore_then_gap_catch_up_starts_after_restored_seq() {
    let mut rig = sse();
    rig.open();
    rig.machine
        .restore_applied(KEY, 10, 1, &mut rig.out)
        .unwrap();
    finish_open(&mut rig, 1);
    rig.out.clear();
    rig.frame(12, 2);
    assert!(rig.out.deliver.is_empty());
    assert!(matches!(
        last_catch_up(&rig.out),
        StreamSync::CatchUp {
            from_seq: 11,
            to_seq: Some(11),
            ..
        }
    ));
}

#[test]
fn empty_bounded_catch_up_is_treated_as_failure() {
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
