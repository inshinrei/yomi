use yomi_storage::{
    LeaseWrite, OutboxClaim, OutboxFail, OutboxInsert, OutboxPark, OutboxRow, OutboxState,
    StorageError, StorageTx,
};

use super::outbox_v05_tests::CountTx;

impl StorageTx for CountTx<'_> {
    fn put_entity(&mut self, kind: u16, local: u64, bytes: &[u8]) -> Result<(), StorageError> {
        self.bump();
        self.tx.put_entity(kind, local, bytes)
    }
    fn entity_bytes(&mut self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.bump();
        self.tx.entity_bytes(kind, local)
    }
    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        self.bump();
        self.tx.insert_outbox(row)
    }
    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        self.bump();
        self.tx.outbox_row(seq_id)
    }
    fn outbox_state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        self.bump();
        self.tx.outbox_state(seq_id)
    }
    fn claim_outbox(
        &mut self,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError> {
        self.bump();
        self.tx.claim_outbox(now_ms, lease_ms)
    }
    fn fail_outbox(&mut self, fail: &OutboxFail) -> Result<LeaseWrite, StorageError> {
        self.bump();
        self.tx.fail_outbox(fail)
    }
    fn park_outbox(&mut self, park: &OutboxPark) -> Result<LeaseWrite, StorageError> {
        self.bump();
        self.tx.park_outbox(park)
    }
    fn wake_outbox(
        &mut self,
        waiting_kind: u16,
        waiting_local: u64,
    ) -> Result<usize, StorageError> {
        self.bump();
        self.tx.wake_outbox(waiting_kind, waiting_local)
    }
    fn prune_outbox_dead_letter(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError> {
        self.bump();
        self.tx
            .prune_outbox_dead_letter(now_ms, max_age_ms, max_rows)
    }
    fn put_ack_marker(&mut self, kind: u16, local: u64, marker: &str) -> Result<(), StorageError> {
        self.bump();
        self.tx.put_ack_marker(kind, local, marker)
    }
    fn complete_outbox(&mut self, seq_id: u64, lease_gen: u64) -> Result<LeaseWrite, StorageError> {
        self.bump();
        self.tx.complete_outbox(seq_id, lease_gen)
    }
    fn lease_ack(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
    ) -> Result<Option<yomi_storage::LeaseAck>, StorageError> {
        self.bump();
        self.tx.lease_ack(seq_id, lease_gen)
    }

    fn put_poll_url(&mut self, url: &str) -> Result<(), StorageError> {
        self.bump();
        self.tx.put_poll_url(url)
    }

    fn clear_poll_url(&mut self) -> Result<(), StorageError> {
        self.bump();
        self.tx.clear_poll_url()
    }

    fn insert_upload(&mut self, row: &yomi_storage::UploadInsert<'_>) -> Result<u64, StorageError> {
        self.bump();
        self.tx.insert_upload(row)
    }

    fn upload_row(
        &mut self,
        upload_id: u64,
    ) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        self.bump();
        self.tx.upload_row(upload_id)
    }

    fn active_uploads(&mut self) -> Result<Vec<yomi_storage::UploadRow>, StorageError> {
        self.bump();
        self.tx.active_uploads()
    }

    fn ack_upload(
        &mut self,
        upload_id: u64,
        acked_offset: u64,
        upload_url: Option<&str>,
    ) -> Result<(), StorageError> {
        self.bump();
        self.tx.ack_upload(upload_id, acked_offset, upload_url)
    }

    fn delete_upload(
        &mut self,
        upload_id: u64,
    ) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        self.bump();
        self.tx.delete_upload(upload_id)
    }

    fn raise_send_barrier(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<(), StorageError> {
        self.bump();
        self.tx.raise_send_barrier(parent_kind, parent_local)
    }

    fn clear_send_barrier(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<(), StorageError> {
        self.bump();
        self.tx.clear_send_barrier(parent_kind, parent_local)
    }

    fn send_barrier_held(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<bool, StorageError> {
        self.bump();
        self.tx.send_barrier_held(parent_kind, parent_local)
    }

    fn upload_count_for_parent(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<u64, StorageError> {
        self.bump();
        self.tx.upload_count_for_parent(parent_kind, parent_local)
    }
}
