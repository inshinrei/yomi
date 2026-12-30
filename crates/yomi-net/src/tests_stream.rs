use alloc::vec::Vec;

use yomi_prim::CancelGen;

use crate::{StreamCmd, StreamConfig, StreamKey, StreamKind, StreamMachine, StreamOut, StreamSync};

pub(crate) const WS_URL: &str = "wss://stream.example/ws";
pub(crate) const SSE_URL: &str = "https://stream.example/sse";
pub(crate) const KEY: StreamKey = StreamKey(1);

pub(crate) struct Rig {
    pub machine: StreamMachine,
    pub out: StreamOut,
    pub cancel: CancelGen,
    kind: StreamKind,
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
            kind,
        }
    }

    pub fn url(&self) -> &'static str {
        match self.kind {
            StreamKind::WebSocket => WS_URL,
            StreamKind::Sse => SSE_URL,
        }
    }

    pub fn ready(&mut self) {
        self.machine.set_session_live(true, 0, &mut self.out);
        self.machine.set_online(true, 0, &mut self.out);
        self.machine.set_url(self.url(), 0, &mut self.out).unwrap();
        self.machine
            .add_stream(KEY, None, 0, &mut self.out)
            .unwrap();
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

pub(crate) fn last_resync(out: &StreamOut) -> StreamSync {
    *out.sync
        .iter()
        .rev()
        .find(|sync| matches!(sync, StreamSync::Resync { .. }))
        .expect("resync")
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
            assert_eq!(url.as_str(), WS_URL);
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
fn websocket_accepts_ws_urls_and_sse_stays_http() {
    let mut ws = Rig::new(StreamKind::WebSocket);
    assert_eq!(
        ws.machine
            .set_url("https://stream.example/ws", 0, &mut ws.out),
        Err(crate::StreamError::Url)
    );
    ws.machine.set_url(WS_URL, 0, &mut ws.out).unwrap();
    ws.machine
        .set_url("ws://stream.example/ws", 0, &mut ws.out)
        .unwrap();
    let mut sse = Rig::new(StreamKind::Sse);
    assert_eq!(
        sse.machine.set_url(WS_URL, 0, &mut sse.out),
        Err(crate::StreamError::Url)
    );
    sse.machine.set_url(SSE_URL, 0, &mut sse.out).unwrap();
    assert_eq!(
        sse.machine.set_url("/sse", 0, &mut sse.out),
        Err(crate::StreamError::Url)
    );
    assert_eq!(
        sse.machine
            .set_url("https://user:secret@stream.example/sse", 0, &mut sse.out),
        Err(crate::StreamError::Url)
    );
}

#[test]
fn config_clamps_zero_timeouts_and_stream_cap() {
    let config = StreamConfig {
        connect_timeout_ms: 0,
        max_streams: 0,
        ..StreamConfig::DEFAULT
    }
    .clamped();
    assert_eq!(config.connect_timeout_ms, 1);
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
fn stream_registration_is_explicit_and_full_returns_at_add() {
    let mut rig = Rig::with_config(
        StreamKind::Sse,
        StreamConfig {
            max_streams: 1,
            ..StreamConfig::DEFAULT
        },
    );
    rig.open();
    rig.out.clear();
    assert_eq!(
        rig.machine.add_stream(KEY, None, 1, &mut rig.out),
        Err(crate::StreamError::Duplicate)
    );
    assert_eq!(
        rig.machine.add_stream(StreamKey(2), None, 1, &mut rig.out),
        Err(crate::StreamError::Full)
    );
    rig.machine
        .on_frame(rig.cancel, StreamKey(2), 1, b"b".to_vec(), 1, &mut rig.out);
    assert!(rig.out.deliver.is_empty());
    rig.frame(1, 1);
    assert_eq!(delivered(&rig.out), [1]);
    rig.machine.remove_stream(KEY);
    rig.out.clear();
    rig.frame(2, 2);
    assert!(rig.out.deliver.is_empty());
}
