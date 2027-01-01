use yomi_id::{EntityKey, EntityKind};

/// How a `Put` changes the stored parent.
///
/// Producers default to [`ParentWrite::Keep`]. `None` is not a parent write:
/// Keep preserves the stored parent, Set replaces it, and Clear removes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParentWrite {
    #[default]
    Keep,
    Set(EntityKey),
    Clear,
}

/// How a `Put` changes the stored list rank.
///
/// Keep preserves the stored rank. A new row with Keep defaults to `local`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RankWrite {
    #[default]
    Keep,
    Set(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DbOp {
    Put {
        key: EntityKey,
        parent: ParentWrite,
        rank: RankWrite,
        bytes: Vec<u8>,
    },
    /// Apply reads the stored parent. The op itself carries no parent field.
    Delete { key: EntityKey },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadSpec {
    Key(EntityKey),
    Kind { kind: EntityKind, limit: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetEffect {
    pub req_id: u64,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlobEffect {
    Stat { id: [u8; 16] },
    Remove { id: [u8; 16] },
    Evict { max_bytes: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    DbWriteBatch { tx_id: u64, ops: Vec<DbOp> },
    DbRead { read_id: u64, spec: ReadSpec },
    Net(NetEffect),
    ScheduleTimer { timer_id: u32, delay_ms: u64 },
    CancelTimer { timer_id: u32 },
    EmitQueryDeltas { frame_bytes: Vec<u8> },
    Blob(BlobEffect),
}
