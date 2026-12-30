use alloc::vec::Vec;

use yomi_prim::CancelGen;

use crate::{StreamCmd, StreamConfig, StreamKey, StreamKind, StreamMachine, StreamOut, StreamSync};

pub(crate) const URL: &str = "https://stream.example/ws";
pub(crate) const KEY: StreamKey = StreamKey(1);

pub(crate) struct Rig {
    pub machine: StreamMachine,
    pub out: StreamOut,
    pub cancel: CancelGen,
}

impl Rig {
    pub fn new(kind: StreamKind) -> Self {
        Self::with_config(kind, StreamConfig::DEFAULT)
    }

    pub fn with_config(kind: StreamKind, config: StreamConfig) -> Self {
        Self {
            machine: StreamMachine::new(kind, config),
            out: StreamOut::new(),
            cancel: CancelGen::default(),
        }
    }

    pub fn ready(&mut self) {
        self.machine.set_session_live(true, 0, &mut self.out);
        self.machine.set_online(true, 0, &mut self.out);
        self.machine.set_url(URL, 0, &mut self.out).unwrap();
        self.cancel = connect_gen(&self.out);
    }

    pub fn open(&mut self) {
        self.ready();
        self.machine.on_connected(self.cancel, 0, &mut self.out);
    }

    pub fn frame(&mut self, seq: u64, now_ms: u64) {
        self.machine.on_frame(
            self.cancel,
            KEY,
            seq,
            seq.to_le_bytes().to_vec(),
            now_ms,
            &mut self.out,
        );
    }
}

pub(crate) fn connect_gen(out: &StreamOut) -> CancelGen {
    out.cmd
        .iter()
        .rev()
        .find_map(|cmd| match cmd {
            StreamCmd::Connect { cancel_gen, .. } => Some(*cancel_gen),
            StreamCmd::Close { .. } | StreamCmd::Heartbeat { .. } => None,
        })
        .expect("connect")
}

pub(crate) fn delivered(out: &StreamOut) -> Vec<u64> {
    out.deliver.iter().map(|frame| frame.seq).collect()
}

pub(crate) fn last_catch_up(out: &StreamOut) -> StreamSync {
    *out.sync
        .iter()
        .rev()
        .find(|sync| matches!(sync, StreamSync::CatchUp { .. }))
        .expect("catch-up")
}

#[test]
fn connect_emits_url_without_credentials_and_open_sets_heartbeat() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.ready();
    match &rig.out.cmd[0] {
        StreamCmd::Connect {
            kind,
            url,
            timeout_ms,
            ..
        } => {
            assert_eq!(*kind, StreamKind::WebSocket);
            assert_eq!(url.as_str(), URL);
            assert_eq!(*timeout_ms, 10_000);
        }
        StreamCmd::Close { .. } | StreamCmd::Heartbeat { .. } => panic!("connect"),
    }
    assert_eq!(rig.machine.next_due_ms(), Some(10_000));
    rig.machine.on_connected(rig.cancel, 1, &mut rig.out);
    assert_eq!(rig.machine.next_due_ms(), Some(15_001));
}

#[test]
fn websocket_heartbeat_then_reply_reschedules() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.open();
    rig.out.clear();
    rig.machine.tick(15_000, &mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Heartbeat { .. }));
    assert_eq!(rig.machine.next_due_ms(), Some(25_000));
    rig.machine.on_heartbeat(rig.cancel, 15_100);
    assert_eq!(rig.machine.next_due_ms(), Some(30_100));
}

#[test]
fn missed_websocket_pong_reconnects_after_backoff() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.open();
    rig.out.clear();
    rig.machine.tick(15_000, &mut rig.out);
    rig.out.clear();
    rig.machine.tick(25_000, &mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Close { .. }));
    assert_eq!(rig.machine.next_due_ms(), Some(26_000));
    rig.out.clear();
    rig.machine.tick(26_000, &mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Connect { .. }));
}

#[test]
fn sse_idle_uses_frames_and_keepalive_not_heartbeat() {
    let mut rig = Rig::new(StreamKind::Sse);
    rig.open();
    assert_eq!(rig.machine.next_due_ms(), Some(45_000));
    rig.out.clear();
    rig.machine.tick(15_000, &mut rig.out);
    assert!(rig.out.cmd.is_empty());
    rig.machine.on_keepalive(rig.cancel, 10_000);
    assert_eq!(rig.machine.next_due_ms(), Some(55_000));
    rig.frame(1, 20_000);
    assert_eq!(rig.machine.next_due_ms(), Some(65_000));
    rig.out.clear();
    rig.machine.tick(65_000, &mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Close { .. }));
}

#[test]
fn silent_connect_expires_and_paused_emits_no_timer() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.ready();
    assert_eq!(rig.machine.next_due_ms(), Some(10_000));
    rig.out.clear();
    rig.machine.tick(10_000, &mut rig.out);
    assert!(matches!(rig.out.cmd[0], StreamCmd::Close { .. }));
    rig.machine.set_online(false, 10_000, &mut rig.out);
    assert!(rig.machine.next_due_ms().is_none());
}

#[test]
fn stale_connection_frame_is_dropped() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.ready();
    let stale = rig.cancel;
    rig.out.clear();
    rig.machine.tick(10_000, &mut rig.out);
    rig.machine.tick(11_000, &mut rig.out);
    rig.cancel = connect_gen(&rig.out);
    rig.machine.on_connected(rig.cancel, 11_000, &mut rig.out);
    rig.out.clear();
    rig.machine
        .on_frame(stale, KEY, 1, b"x".to_vec(), 11_000, &mut rig.out);
    assert!(rig.out.deliver.is_empty());
    rig.frame(1, 11_000);
    assert_eq!(delivered(&rig.out), [1]);
}

#[test]
fn in_order_frames_deliver_and_duplicates_drop() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.open();
    rig.out.clear();
    rig.frame(1, 1);
    rig.frame(2, 2);
    rig.frame(2, 3);
    rig.frame(1, 4);
    assert_eq!(delivered(&rig.out), [1, 2]);
}

#[test]
fn url_rejects_relative_and_userinfo() {
    let mut rig = Rig::new(StreamKind::Sse);
    assert_eq!(
        rig.machine.set_url("/sse", 0, &mut rig.out),
        Err(crate::StreamError::Url)
    );
    assert_eq!(
        rig.machine
            .set_url("https://user:secret@stream.example/sse", 0, &mut rig.out),
        Err(crate::StreamError::Url)
    );
}

#[test]
fn config_clamps_gap_cap_and_zero_timeouts() {
    let config = StreamConfig {
        connect_timeout_ms: 0,
        gap_frames: 1_000,
        max_streams: 0,
        ..StreamConfig::DEFAULT
    }
    .clamped();
    assert_eq!(config.connect_timeout_ms, 1);
    assert_eq!(config.gap_frames, crate::GAP_FRAME_CAP);
    assert_eq!(config.max_streams, 1);
    let mut rig = Rig::with_config(
        StreamKind::Sse,
        StreamConfig {
            connect_timeout_ms: 0,
            ..StreamConfig::DEFAULT
        },
    );
    rig.ready();
    match &rig.out.cmd[0] {
        StreamCmd::Connect { timeout_ms, .. } => assert_eq!(*timeout_ms, 1),
        StreamCmd::Close { .. } | StreamCmd::Heartbeat { .. } => panic!("connect"),
    }
}

#[test]
fn stream_cap_drops_a_new_key() {
    let mut rig = Rig::with_config(
        StreamKind::Sse,
        StreamConfig {
            max_streams: 1,
            ..StreamConfig::DEFAULT
        },
    );
    rig.open();
    rig.out.clear();
    rig.frame(1, 1);
    rig.machine
        .on_frame(rig.cancel, StreamKey(2), 1, b"b".to_vec(), 1, &mut rig.out);
    assert_eq!(rig.out.deliver.len(), 1);
    assert_eq!(rig.out.deliver[0].stream, KEY);
}

#[test]
fn ack_does_not_run_ahead_of_delivery() {
    let mut rig = Rig::new(StreamKind::WebSocket);
    rig.open();
    rig.out.clear();
    rig.frame(4, 1);
    rig.machine.ack_applied(KEY, 9);
    assert_eq!(rig.machine.applied_seq(KEY), Some(0));
    rig.machine.ack_applied(KEY, 4);
    assert_eq!(rig.machine.applied_seq(KEY), Some(4));
}
