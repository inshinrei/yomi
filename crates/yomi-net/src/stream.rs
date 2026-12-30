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
/// `to_seq` of `None` is an open-ended range through the current head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamSync {
    CatchUp {
        stream: StreamKey,
        from_seq: u64,
        to_seq: Option<u64>,
        catch_gen: CancelGen,
    },
    Resync {
        stream: StreamKey,
        catch_gen: CancelGen,
    },
}

/// In-order frame for the caller to apply and commit with its seq.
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
    Duplicate,
    Unknown,
}

/// Shared pending-gap budget for the whole machine.
pub const GAP_FRAME_CAP: usize = 256;
/// Shared pending-gap byte budget for the whole machine.
pub const GAP_BYTE_CAP: usize = 256 * 1024;
