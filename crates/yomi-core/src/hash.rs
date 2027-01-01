use yomi_id::EntityKey;
use yomi_prim::Lane;

use crate::effect::{BlobEffect, DbOp, Effect, ParentWrite, RankWrite, ReadSpec};
use crate::lifecycle::LifecycleState;
use crate::work::PendingWork;

const OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
const PRIME: u64 = 0x100_0000_01B3;

pub struct StateHasher {
    hash: u64,
}

impl StateHasher {
    pub(crate) const fn from_hash(hash: u64) -> Self {
        Self { hash }
    }

    pub(crate) const fn finish(self) -> u64 {
        self.hash
    }

    pub fn mix_u64(&mut self, value: u64) {
        self.hash = mix(self.hash, value);
    }

    pub fn mix_bytes(&mut self, bytes: &[u8]) {
        self.hash = mix_bytes(self.hash, bytes);
    }
}

pub(crate) const fn start() -> u64 {
    OFFSET
}

pub(crate) fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(PRIME)
}

pub(crate) fn mix_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    hash = mix(hash, bytes.len() as u64);
    for chunk in bytes.chunks(8) {
        let mut word = [0u8; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        hash = mix(hash, u64::from_le_bytes(word));
    }
    hash
}

pub(crate) fn mix_key(hash: u64, key: EntityKey) -> u64 {
    mix(mix(hash, u64::from(key.kind.0)), key.local_raw)
}

fn mix_rank_write(hash: u64, rank: RankWrite) -> u64 {
    match rank {
        RankWrite::Keep => mix(hash, 0),
        RankWrite::Set(value) => mix(mix(hash, 1), value),
    }
}

fn mix_parent_write(hash: u64, parent: ParentWrite) -> u64 {
    match parent {
        ParentWrite::Keep => mix(hash, 0),
        ParentWrite::Set(key) => mix_key(mix(hash, 1), key),
        ParentWrite::Clear => mix(hash, 2),
    }
}

pub(crate) fn mix_lifecycle(mut hash: u64, state: LifecycleState) -> u64 {
    hash = mix(hash, u64::from(state.online()));
    hash = mix(hash, u64::from(state.visible()));
    hash = mix(hash, u64::from(state.leader()));
    hash = mix(hash, u64::from(state.suspending()));
    mix(hash, state.deadline_ms())
}

pub(crate) fn mix_effect(mut hash: u64, effect: &Effect) -> u64 {
    match effect {
        Effect::DbWriteBatch { tx_id, ops } => {
            hash = mix(hash, 1);
            hash = mix(hash, *tx_id);
            hash = mix(hash, ops.len() as u64);
            for op in ops {
                hash = mix_op(hash, op);
            }
            hash
        }
        Effect::DbRead { read_id, spec } => {
            hash = mix(hash, 2);
            hash = mix(hash, *read_id);
            mix_spec(hash, spec)
        }
        Effect::Net(net) => {
            hash = mix(hash, 3);
            hash = mix(hash, net.req_id);
            mix_bytes(hash, &net.body)
        }
        Effect::ScheduleTimer { timer_id, delay_ms } => {
            hash = mix(hash, 4);
            hash = mix(hash, u64::from(*timer_id));
            mix(hash, *delay_ms)
        }
        Effect::CancelTimer { timer_id } => {
            hash = mix(hash, 5);
            mix(hash, u64::from(*timer_id))
        }
        Effect::EmitQueryDeltas { frame_bytes } => {
            hash = mix(hash, 6);
            mix_bytes(hash, frame_bytes)
        }
        Effect::Blob(blob) => {
            hash = mix(hash, 7);
            mix_blob(hash, *blob)
        }
    }
}

fn mix_op(mut hash: u64, op: &DbOp) -> u64 {
    match op {
        DbOp::Put {
            key,
            parent,
            rank,
            bytes,
        } => {
            hash = mix(hash, 1);
            hash = mix_key(hash, *key);
            hash = mix_parent_write(hash, *parent);
            hash = mix_rank_write(hash, *rank);
            mix_bytes(hash, bytes)
        }
        DbOp::Delete { key } => {
            hash = mix(hash, 2);
            mix_key(hash, *key)
        }
    }
}

fn mix_spec(mut hash: u64, spec: &ReadSpec) -> u64 {
    match spec {
        ReadSpec::Key(key) => {
            hash = mix(hash, 1);
            mix_key(hash, *key)
        }
        ReadSpec::Kind { kind, limit } => {
            hash = mix(hash, 2);
            hash = mix(hash, u64::from(kind.0));
            mix(hash, u64::from(*limit))
        }
    }
}

fn mix_blob(mut hash: u64, blob: BlobEffect) -> u64 {
    match blob {
        BlobEffect::Stat { id } => {
            hash = mix(hash, 1);
            mix_bytes(hash, &id)
        }
        BlobEffect::Remove { id } => {
            hash = mix(hash, 2);
            mix_bytes(hash, &id)
        }
        BlobEffect::Evict { max_bytes } => {
            hash = mix(hash, 3);
            mix(hash, max_bytes)
        }
    }
}

pub(crate) fn mix_work(mut hash: u64, lane: Lane, work: &PendingWork) -> u64 {
    hash = mix(hash, lane as u64);
    match work {
        PendingWork::Command { cmd_id, payload } => {
            hash = mix(hash, 1);
            hash = mix(hash, u64::from(*cmd_id));
            mix_bytes(hash, payload.as_slice())
        }
        PendingWork::Inbound(bytes) => {
            hash = mix(hash, 2);
            mix_bytes(hash, bytes)
        }
        PendingWork::Timer { timer_id } => {
            hash = mix(hash, 3);
            mix(hash, u64::from(*timer_id))
        }
        PendingWork::Idle => mix(hash, 4),
    }
}
