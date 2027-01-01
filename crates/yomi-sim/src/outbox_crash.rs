use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_storage::{IdRow, OutboxInsert, OutboxRow, RemoteKey, StorageError, StorageTx};

use std::vec::Vec;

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
    next_seq: u64,
}

impl MemTxStore {
    pub fn replay(crash: CommitCrash) -> Self {
        let committed = Self::default();
        if crash == CommitCrash::BeforeBegin {
            return committed;
        }
        let mut pending = committed.clone();
        if pending
            .put_entity(
                target().kind.0,
                target().local_raw,
                b"optimistic",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Keep,
            )
            .is_err()
        {
            return committed;
        }
        if crash == CommitCrash::AfterDomain {
            return committed;
        }
        let Ok(payload) = payload() else {
            return committed;
        };
        if OutboxWorker::enqueue_in_tx(&mut pending, target(), 1, &payload, 11).is_err() {
            return committed;
        }
        if crash == CommitCrash::AfterCommit {
            pending
        } else {
            committed
        }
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

impl yomi_storage::IdWrite for MemTxStore {
    fn insert_id(&mut self, _row: &IdRow) -> Result<(), StorageError> {
        Ok(())
    }

    fn delete_id(&mut self, _kind: u16, _local: u64) -> Result<bool, StorageError> {
        Ok(false)
    }

    fn id_by_local(&mut self, _kind: u16, _local: u64) -> Result<Option<IdRow>, StorageError> {
        Ok(None)
    }

    fn id_by_remote(&mut self, _key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        Ok(None)
    }

    fn insert_alias(
        &mut self,
        _kind: u16,
        _dropped: u64,
        _winner: u64,
    ) -> Result<(), StorageError> {
        Ok(())
    }

    fn alias_winner(&mut self, _kind: u16, _dropped: u64) -> Result<Option<u64>, StorageError> {
        Ok(None)
    }

    fn retarget_alias(&mut self, _kind: u16, _from: u64, _to: u64) -> Result<(), StorageError> {
        Ok(())
    }

    fn id_high_water(&mut self) -> Result<u64, StorageError> {
        Ok(0)
    }

    fn alias_count(&mut self) -> Result<u64, StorageError> {
        Ok(0)
    }

    fn note_local(&mut self, _local: u64) -> Result<(), StorageError> {
        Ok(())
    }

    fn scoped_children(
        &mut self,
        _parent_kind: u16,
        _parent_local: u64,
    ) -> Result<Vec<(u16, u64, i64)>, StorageError> {
        Ok(Vec::new())
    }

    fn rewrite_outbox_local(
        &mut self,
        _kind: u16,
        _dropped: u64,
        _winner: u64,
    ) -> Result<(), StorageError> {
        Ok(())
    }

    fn evict_alias(&mut self) -> Result<(), StorageError> {
        Ok(())
    }
}

impl StorageTx for MemTxStore {
    fn put_entity(
        &mut self,
        kind: u16,
        local: u64,
        bytes: &[u8],
        _parent: yomi_storage::EntityParentWrite,
        _rank: yomi_storage::EntityRankWrite,
    ) -> Result<(), StorageError> {
        if kind != target().kind.0 || local != target().local_raw {
            return Err(StorageError::Constraint);
        }
        self.entity = Some(bytes.to_vec());
        Ok(())
    }

    fn entity_bytes(&mut self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        if kind != target().kind.0 || local != target().local_raw {
            return Ok(None);
        }
        Ok(self.entity.clone())
    }

    fn entity_parent(
        &mut self,
        _kind: u16,
        _local: u64,
    ) -> Result<Option<(u16, u64)>, StorageError> {
        Ok(None)
    }

    fn delete_entity(&mut self, kind: u16, local: u64) -> Result<(), StorageError> {
        if kind != target().kind.0 || local != target().local_raw {
            return Err(StorageError::Constraint);
        }
        self.entity = None;
        Ok(())
    }

    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        self.next_seq = self.next_seq.saturating_add(1);
        self.outbox = Some(row.payload.to_vec());
        Ok(self.next_seq)
    }

    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        match &self.outbox {
            Some(payload) if seq_id == self.next_seq => Ok(Some(OutboxRow {
                seq_id,
                target_kind: target().kind.0,
                target_local: target().local_raw,
                op_kind: 1,
                payload: payload.clone(),
                created_at_ms: 11,
                status: 0,
            })),
            _ => Ok(None),
        }
    }

    fn outbox_state(
        &mut self,
        _seq_id: u64,
    ) -> Result<Option<yomi_storage::OutboxState>, StorageError> {
        Err(StorageError::Constraint)
    }

    fn claim_outbox(
        &mut self,
        _now_ms: u64,
        _lease_ms: u64,
    ) -> Result<Option<yomi_storage::OutboxClaim>, StorageError> {
        Err(StorageError::Constraint)
    }

    fn fail_outbox(
        &mut self,
        _fail: &yomi_storage::OutboxFail,
    ) -> Result<yomi_storage::LeaseWrite, StorageError> {
        Err(StorageError::Constraint)
    }

    fn prune_outbox_dead_letter(
        &mut self,
        _now_ms: u64,
        _max_age_ms: u64,
        _max_rows: usize,
    ) -> Result<usize, StorageError> {
        Err(StorageError::Constraint)
    }

    fn park_outbox(
        &mut self,
        _park: &yomi_storage::OutboxPark,
    ) -> Result<yomi_storage::LeaseWrite, StorageError> {
        Err(StorageError::Constraint)
    }

    fn wake_outbox(
        &mut self,
        _waiting_kind: u16,
        _waiting_local: u64,
    ) -> Result<usize, StorageError> {
        Err(StorageError::Constraint)
    }

    fn put_ack_marker(
        &mut self,
        _kind: u16,
        _local: u64,
        _marker: &str,
    ) -> Result<(), StorageError> {
        Err(StorageError::Constraint)
    }

    fn complete_outbox(
        &mut self,
        _seq_id: u64,
        _lease_gen: u64,
    ) -> Result<yomi_storage::LeaseWrite, StorageError> {
        Err(StorageError::Constraint)
    }

    fn lease_ack(
        &mut self,
        _seq_id: u64,
        _lease_gen: u64,
    ) -> Result<Option<yomi_storage::LeaseAck>, StorageError> {
        Err(StorageError::Constraint)
    }

    fn put_poll_url(&mut self, _url: &str) -> Result<(), StorageError> {
        Err(StorageError::Constraint)
    }

    fn clear_poll_url(&mut self) -> Result<(), StorageError> {
        Err(StorageError::Constraint)
    }

    fn insert_upload(
        &mut self,
        _row: &yomi_storage::UploadInsert<'_>,
    ) -> Result<u64, StorageError> {
        Err(StorageError::Constraint)
    }

    fn upload_row(
        &mut self,
        _upload_id: u64,
    ) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        Err(StorageError::Constraint)
    }

    fn active_uploads(&mut self) -> Result<Vec<yomi_storage::UploadRow>, StorageError> {
        Err(StorageError::Constraint)
    }

    fn ack_upload(
        &mut self,
        _upload_id: u64,
        _acked_offset: u64,
        _upload_url: Option<&str>,
    ) -> Result<(), StorageError> {
        Err(StorageError::Constraint)
    }

    fn delete_upload(
        &mut self,
        _upload_id: u64,
    ) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        Err(StorageError::Constraint)
    }

    fn set_outbox_parent(
        &mut self,
        _seq_id: u64,
        _parent_kind: u16,
        _parent_local: u64,
    ) -> Result<(), StorageError> {
        Err(StorageError::Constraint)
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
