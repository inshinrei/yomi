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

    fn ack_marker(&mut self, kind: u16, local: u64) -> Result<Option<String>, StorageError> {
        self.outbox_ops()?.ack_marker(kind, local)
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
    ) -> Result<yomi_storage::LeaseAck, StorageError> {
        self.outbox_ops()?.lease_ack(seq_id, lease_gen)
    }

    fn target_acked(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        self.outbox_ops()?.target_acked(kind, local)
    }

    fn canonical_local(&mut self, kind: u16, local: u64) -> Result<u64, StorageError> {
        self.outbox_ops()?.canonical_local(kind, local)
    }

    fn retarget_ack_marker(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError> {
        self.outbox_ops()?
            .retarget_ack_marker(kind, dropped, winner)
    }
}
