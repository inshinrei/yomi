use yomi_id::{EntityKey, EntityKind, LocalPayload};

/// Crash points on the optimistic-row + outbox `write_tx` path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitCrash {
    BeforeBegin,
    AfterDomain,
    AfterOutbox,
    BeforeCommit,
    AfterCommit,
}

pub const CRASH_POINTS: [CommitCrash; 5] = [
    CommitCrash::BeforeBegin,
    CommitCrash::AfterDomain,
    CommitCrash::AfterOutbox,
    CommitCrash::BeforeCommit,
    CommitCrash::AfterCommit,
];

pub fn target() -> EntityKey {
    EntityKey {
        kind: EntityKind(1),
        local_raw: 9,
    }
}

pub fn payload() -> Result<LocalPayload, yomi_id::CodecError> {
    LocalPayload::encode(1, target(), &[])
}

/// In-memory transaction used on every target, including wasm32.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemTxStore {
    entity: Option<Vec<u8>>,
    outbox: Option<Vec<u8>>,
}

impl MemTxStore {
    pub fn replay(crash: CommitCrash) -> Self {
        let mut pending = Self::default();
        match crash {
            CommitCrash::BeforeBegin => {}
            CommitCrash::AfterDomain => pending.entity = Some(b"optimistic".to_vec()),
            CommitCrash::AfterOutbox | CommitCrash::BeforeCommit => {
                pending.entity = Some(b"optimistic".to_vec());
                pending.outbox = payload().ok().map(|item| item.as_bytes().to_vec());
            }
            CommitCrash::AfterCommit => {
                pending.entity = Some(b"optimistic".to_vec());
                pending.outbox = payload().ok().map(|item| item.as_bytes().to_vec());
                return pending;
            }
        }
        Self::default()
    }

    pub fn both_or_neither(&self) -> bool {
        self.entity.is_some() == self.outbox.is_some()
    }

    pub fn hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325;
        hash = fold(hash, self.entity.as_deref().unwrap_or(&[]));
        hash = fold(hash, self.outbox.as_deref().unwrap_or(&[]));
        hash
    }
}

fn fold(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::{CRASH_POINTS, CommitCrash, MemTxStore};

    #[test]
    fn memory_crash_replay_is_atomic_and_deterministic() {
        for crash in CRASH_POINTS {
            let first = MemTxStore::replay(crash);
            let second = MemTxStore::replay(crash);
            assert_eq!(first, second, "{crash:?}");
            assert_eq!(first.hash(), second.hash(), "{crash:?}");
            assert!(first.both_or_neither(), "{crash:?}");
            match crash {
                CommitCrash::AfterCommit => {
                    assert!(first.entity.is_some());
                    assert!(first.outbox.is_some());
                }
                _ => {
                    assert!(first.entity.is_none());
                    assert!(first.outbox.is_none());
                }
            }
        }
    }
}
