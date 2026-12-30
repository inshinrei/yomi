use alloc::vec::Vec;

use yomi_id::EntityKey;
use yomi_prim::CancelGen;

use crate::types::NetAbort;

/// One subscribe or renew batch. The codec edge encodes `(kind, keys)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterestBatch {
    pub kind: u16,
    pub keys: Vec<EntityKey>,
    pub req_id: u64,
    pub cancel_gen: CancelGen,
    pub timeout_ms: u32,
}

/// Collected InterestSet output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InterestOut {
    pub subscribe: Vec<InterestBatch>,
    pub abort: Vec<NetAbort>,
}

impl InterestOut {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.subscribe.clear();
        self.abort.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterestError {
    Full,
    Unknown,
    Kind,
}
