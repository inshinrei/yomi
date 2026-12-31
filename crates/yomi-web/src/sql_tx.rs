use yomi_storage::{
    IdWrite, LeaseWrite, OutboxClaim, OutboxFail, OutboxInsert, OutboxPark, OutboxRow, OutboxState,
    StorageError, StorageTx,
};

use crate::sql::Writer;

impl StorageTx for Writer<'_> {
    fn put_entity(&mut self, kind: u16, local: u64, bytes: &[u8]) -> Result<(), StorageError> {
        IdWrite::note_local(self, local)?;
        self.domain()?.put_entity(kind, local, bytes)
    }

    fn entity_bytes(&mut self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.domain()?.entity_bytes(kind, local)
    }

    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        IdWrite::note_local(self, row.target_local)?;
        self.domain()?.insert_outbox(row)
    }

    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        self.domain()?.outbox_row(seq_id)
    }

    fn outbox_state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        self.outbox_ops()?.state(seq_id)
    }

    fn claim_outbox(
        &mut self,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError> {
        self.outbox_ops()?.claim(now_ms, lease_ms)
    }

    fn fail_outbox(&mut self, fail: &OutboxFail) -> Result<LeaseWrite, StorageError> {
        self.outbox_ops()?.fail(fail)
    }

    fn park_outbox(&mut self, park: &OutboxPark) -> Result<LeaseWrite, StorageError> {
        self.outbox_ops()?.park(park)
    }

    fn wake_outbox(
        &mut self,
        waiting_kind: u16,
        waiting_local: u64,
    ) -> Result<usize, StorageError> {
        self.outbox_ops()?.wake(waiting_kind, waiting_local)
    }

    fn prune_outbox_dead_letter(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError> {
        self.outbox_ops()?.prune(now_ms, max_age_ms, max_rows)
    }

    fn put_ack_marker(&mut self, kind: u16, local: u64, marker: &str) -> Result<(), StorageError> {
        self.outbox_ops()?.put_ack_marker(kind, local, marker)
    }

    fn complete_outbox(&mut self, seq_id: u64, lease_gen: u64) -> Result<LeaseWrite, StorageError> {
        self.outbox_ops()?.complete(seq_id, lease_gen)
    }

    fn lease_ack(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
    ) -> Result<Option<yomi_storage::LeaseAck>, StorageError> {
        self.outbox_ops()?.lease_ack(seq_id, lease_gen)
    }

    fn put_poll_url(&mut self, url: &str) -> Result<(), StorageError> {
        crate::sql_poll::put_poll_url(self.conn, url)
    }

    fn clear_poll_url(&mut self) -> Result<(), StorageError> {
        crate::sql_poll::clear_poll_url(self.conn)
    }

    fn insert_upload(&mut self, row: &yomi_storage::UploadInsert<'_>) -> Result<u64, StorageError> {
        crate::sql_upload::insert_upload(self.conn, row)
    }

    fn upload_row(
        &mut self,
        upload_id: u64,
    ) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        crate::sql_upload::upload_row(self.conn, upload_id)
    }

    fn active_uploads(&mut self) -> Result<Vec<yomi_storage::UploadRow>, StorageError> {
        crate::sql_upload::active_uploads(self.conn)
    }

    fn ack_upload(
        &mut self,
        upload_id: u64,
        acked_offset: u64,
        upload_url: Option<&str>,
    ) -> Result<(), StorageError> {
        crate::sql_upload::ack_upload(self.conn, upload_id, acked_offset, upload_url)
    }

    fn delete_upload(
        &mut self,
        upload_id: u64,
    ) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        crate::sql_upload::delete_upload(self.conn, upload_id)
    }

    fn raise_send_barrier(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<(), StorageError> {
        crate::sql_upload::raise_send_barrier(self.conn, parent_kind, parent_local)
    }

    fn clear_send_barrier(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<(), StorageError> {
        crate::sql_upload::clear_send_barrier(self.conn, parent_kind, parent_local)
    }

    fn send_barrier_held(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<bool, StorageError> {
        crate::sql_upload::send_barrier_held(self.conn, parent_kind, parent_local)
    }

    fn upload_count_for_parent(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<u64, StorageError> {
        crate::sql_upload::upload_count_for_parent(self.conn, parent_kind, parent_local)
    }
}
