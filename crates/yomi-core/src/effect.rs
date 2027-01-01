use yomi_id::{EntityKey, EntityKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DbOp {
    Put {
        key: EntityKey,
        parent: Option<EntityKey>,
        /// Parent before this write. A move sets this so both parent lists dirty.
        previous_parent: Option<EntityKey>,
        bytes: Vec<u8>,
    },
    Delete {
        key: EntityKey,
        parent: Option<EntityKey>,
    },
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
