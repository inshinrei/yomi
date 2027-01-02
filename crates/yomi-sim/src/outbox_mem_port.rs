use yomi_storage::{
    DurabilityMode, IdRead, IdRow, Migration, OutboxRow, OutboxState, RemoteKey, StorageError,
    StoragePort, StorageTx, StoreRead,
};

use super::outbox_mem::MemOutbox;

impl IdRead for MemOutbox {
    fn id_by_local(&self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError> {
        Ok(self
            .ids
            .iter()
            .find(|row| row.kind == kind && row.local == local)
            .cloned())
    }

    fn id_by_remote(&self, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        key.canonical()?;
        Ok(self.ids.iter().find_map(|row| {
            (row.kind == key.kind
                && row.shape == key.shape
                && row.parent_kind == key.parent_kind
                && row.parent_local == key.parent_local
                && row.remote_int == key.remote_int
                && row.remote_text == key.remote_text)
                .then_some(row.local)
        }))
    }

    fn alias_winner(&self, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError> {
        Ok(self
            .aliases
            .iter()
            .find(|alias| alias.0 == kind && alias.1 == dropped)
            .map(|alias| alias.2))
    }

    fn id_high_water(&self) -> Result<u64, StorageError> {
        Ok(super::outbox_mem::mem_high_water(self))
    }
}

impl StoreRead for MemOutbox {
    fn entity_bytes(&self, _kind: u16, _local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(None)
    }

    fn entity_parent(&self, _kind: u16, _local: u64) -> Result<Option<(u16, u64)>, StorageError> {
        Ok(None)
    }

    fn entity_rev(&self, _kind: u16, _local: u64) -> Result<Option<u64>, StorageError> {
        Ok(None)
    }

    fn list_entities(
        &self,
        _kind: u16,
        _parent: Option<(u16, u64)>,
        _limit: u32,
    ) -> Result<Vec<yomi_storage::EntityListRow>, StorageError> {
        Ok(Vec::new())
    }

    fn entity_order(&self, _kind: u16, _local: u64) -> Result<Option<(u64, u64)>, StorageError> {
        Err(StorageError::Unsupported)
    }

    fn visit_page_stamps(
        &self,
        _kind: u16,
        _parent: Option<(u16, u64)>,
        _scan: yomi_storage::PageScan,
        _limit: u32,
        _visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        Err(StorageError::Unsupported)
    }

    fn outbox_row(&self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        Ok(self
            .rows
            .iter()
            .find(|row| row.seq_id == seq_id)
            .map(|row| OutboxRow {
                seq_id: row.seq_id,
                target_kind: row.target_kind,
                target_local: row.target_local,
                op_kind: row.op_kind,
                payload: row.payload.clone(),
                created_at_ms: row.created_at_ms,
                status: row.status,
            }))
    }

    fn outbox_state(&self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        Ok(self
            .rows
            .iter()
            .find(|row| row.seq_id == seq_id)
            .map(|row| OutboxState {
                seq_id: row.seq_id,
                target_kind: row.target_kind,
                target_local: row.target_local,
                waiting_kind: row.waiting_kind,
                waiting_local: row.waiting_local,
                created_at_ms: row.created_at_ms,
                lease_until_ms: row.lease_until_ms,
                next_retry_at_ms: row.next_retry_at_ms,
                attempts: row.attempts,
                status: row.status,
                claimable: row.claimable,
                lease_gen: row.lease_gen,
                failed_at_ms: row.failed_at_ms,
            }))
    }

    fn outbox_count(&self) -> Result<u64, StorageError> {
        Ok(self.rows.len() as u64)
    }

    fn entity_count(&self) -> Result<u64, StorageError> {
        Ok(0)
    }

    fn ack_marker(&self, kind: u16, local: u64) -> Result<Option<String>, StorageError> {
        Ok(self
            .markers
            .iter()
            .find(|marker| marker.0 == kind && marker.1 == local)
            .map(|marker| marker.2.clone()))
    }

    fn poll_url(&self) -> Result<Option<String>, StorageError> {
        Ok(self.poll_url.clone())
    }

    fn upload_row(&self, upload_id: u64) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        Ok(self
            .uploads
            .iter()
            .find(|row| row.upload_id == upload_id)
            .cloned())
    }

    fn active_uploads(&self) -> Result<Vec<yomi_storage::UploadRow>, StorageError> {
        let mut rows = self.uploads.clone();
        rows.sort_by_key(|row| (row.created_at_ms, row.upload_id));
        Ok(rows)
    }
}

impl StoragePort for MemOutbox {
    fn durability_mode(&self) -> DurabilityMode {
        DurabilityMode::EphemeralFallback
    }

    fn run_migrations(&mut self, _current: u32, _steps: &[Migration]) -> Result<(), StorageError> {
        Ok(())
    }

    fn write_tx<R>(
        &mut self,
        body: impl FnOnce(&mut dyn StorageTx) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let snap = self.clone();
        match body(self) {
            Ok(value) => Ok(value),
            Err(err) => {
                *self = snap;
                Err(err)
            }
        }
    }

    fn read_tx<R>(
        &self,
        body: impl FnOnce(&dyn StoreRead) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        body(self)
    }

    fn quiesce(&mut self, _deadline_ms: u64) -> Result<(), StorageError> {
        Ok(())
    }
}
