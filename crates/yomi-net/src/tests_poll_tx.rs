use alloc::string::ToString;

use yomi_storage::{
    IdRow, IdWrite, LeaseAck, LeaseWrite, OutboxClaim, OutboxFail, OutboxInsert, OutboxPark,
    OutboxRow, OutboxState, RemoteKey, StorageError, StorageTx,
};

pub(crate) struct CursorTx {
    pub url: Option<alloc::string::String>,
}

impl IdWrite for CursorTx {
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
    ) -> Result<alloc::vec::Vec<(u16, u64, i64)>, StorageError> {
        Ok(alloc::vec::Vec::new())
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

impl StorageTx for CursorTx {
    fn put_entity(&mut self, _kind: u16, _local: u64, _bytes: &[u8]) -> Result<(), StorageError> {
        Ok(())
    }
    fn entity_bytes(
        &mut self,
        _kind: u16,
        _local: u64,
    ) -> Result<Option<alloc::vec::Vec<u8>>, StorageError> {
        Ok(None)
    }
    fn insert_outbox(&mut self, _row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        Ok(0)
    }
    fn outbox_row(&mut self, _seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        Ok(None)
    }
    fn outbox_state(&mut self, _seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        Ok(None)
    }
    fn claim_outbox(
        &mut self,
        _now_ms: u64,
        _lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError> {
        Ok(None)
    }
    fn fail_outbox(&mut self, _fail: &OutboxFail) -> Result<LeaseWrite, StorageError> {
        Ok(LeaseWrite::Stale)
    }
    fn park_outbox(&mut self, _park: &OutboxPark) -> Result<LeaseWrite, StorageError> {
        Ok(LeaseWrite::Stale)
    }
    fn wake_outbox(
        &mut self,
        _waiting_kind: u16,
        _waiting_local: u64,
    ) -> Result<usize, StorageError> {
        Ok(0)
    }
    fn prune_outbox_dead_letter(
        &mut self,
        _now_ms: u64,
        _max_age_ms: u64,
        _max_rows: usize,
    ) -> Result<usize, StorageError> {
        Ok(0)
    }
    fn put_ack_marker(
        &mut self,
        _kind: u16,
        _local: u64,
        _marker: &str,
    ) -> Result<(), StorageError> {
        Ok(())
    }
    fn complete_outbox(
        &mut self,
        _seq_id: u64,
        _lease_gen: u64,
    ) -> Result<LeaseWrite, StorageError> {
        Ok(LeaseWrite::Stale)
    }
    fn lease_ack(
        &mut self,
        _seq_id: u64,
        _lease_gen: u64,
    ) -> Result<Option<LeaseAck>, StorageError> {
        Ok(None)
    }
    fn put_poll_url(&mut self, url: &str) -> Result<(), StorageError> {
        self.url = Some(url.to_string());
        Ok(())
    }
}
