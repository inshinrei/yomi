use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::CancelGen;

/// App-assigned stream identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StreamKey(pub u32);

/// Stream transport. Heartbeat behavior is the only split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StreamKind {
    WebSocket = 0,
    Sse = 1,
}

/// Host-executed connection effects. The host attaches credentials at connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamCmd {
    Connect {
        kind: StreamKind,
        url: CompactString,
        cancel_gen: CancelGen,
        timeout_ms: u32,
    },
    Close {
        cancel_gen: CancelGen,
    },
    Heartbeat {
        cancel_gen: CancelGen,
    },
}

/// Catch-up range or full checkpoint resync. Fenced by `catch_gen`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamSync {
    CatchUp {
        stream: StreamKey,
        from_seq: u64,
        to_seq: u64,
        catch_gen: CancelGen,
    },
    Resync {
        stream: StreamKey,
        catch_gen: CancelGen,
    },
}

/// In-order frame for the caller to apply, then ack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamFrame {
    pub stream: StreamKey,
    pub seq: u64,
    pub bytes: Vec<u8>,
}

/// Collected stream output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamOut {
    pub cmd: Vec<StreamCmd>,
    pub sync: Vec<StreamSync>,
    pub deliver: Vec<StreamFrame>,
}

impl StreamOut {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.cmd.clear();
        self.sync.clear();
        self.deliver.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamError {
    Url,
    Full,
}

/// Hard cap on frames held for one stream while a gap is open.
pub const GAP_FRAME_CAP: u16 = 256;
