use alloc::vec::Vec;

use compact_str::CompactString;

/// Adaptive poll descriptor. `next_due_ms` is the next tick the poller would act on.
///
/// Adaptive rule: each consecutive 304 doubles the wait from `interval_ms`,
/// capped by [`crate::EtagPollConfig::stretch_shift`]. A 2xx resets the wait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollSpec {
    pub key: u32,
    pub interval_ms: u32,
    pub pause_when_hidden: bool,
    pub last_etag: Option<CompactString>,
    pub next_due_ms: u64,
}

/// 2xx body the caller must apply before the poller adopts a new ETag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollApply {
    pub key: u32,
    pub status: u16,
    pub body: Vec<u8>,
    pub etag: Option<CompactString>,
}

/// Collected adaptive-poll output. Sends go through [`crate::NetMachine`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EtagPollOut {
    pub apply: Vec<PollApply>,
}

impl EtagPollOut {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.apply.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EtagPollError {
    Full,
    Duplicate,
    Unknown,
    Target,
}
