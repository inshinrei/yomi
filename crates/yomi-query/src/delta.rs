use yomi_prim::{CancelGen, SmallVec};

use crate::QueryId;

/// View-ready row keyed by `LocalId` (`u64`). `T` is the payload; F-031 windows
/// and F-032 search reuse this shape with a decoded `T`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row<T = Vec<u8>> {
    pub local: u64,
    pub value: T,
}

/// Incremental query result. `order` is present only when painted order changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delta<R = Row> {
    pub query_id: QueryId,
    pub version: u64,
    pub order: Option<Vec<u64>>,
    pub upserted: Vec<R>,
    pub removed: SmallVec<[u64; 8]>,
}

/// Fixed header for binary Delta frames (24 B, align 8).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeltaHeader {
    pub query_id: QueryId,
    pub cancel_gen: CancelGen,
    pub version: u64,
    pub upserted_len: u32,
    pub removed_len: u32,
}

impl DeltaHeader {
    pub fn from_delta<R>(delta: &Delta<R>, cancel_gen: CancelGen) -> Self {
        Self {
            query_id: delta.query_id,
            cancel_gen,
            version: delta.version,
            upserted_len: delta.upserted.len() as u32,
            removed_len: delta.removed.len() as u32,
        }
    }
}

impl<R> Delta<R> {
    pub fn header(&self, cancel_gen: CancelGen) -> DeltaHeader {
        DeltaHeader::from_delta(self, cancel_gen)
    }
}
