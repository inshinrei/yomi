use yomi_storage::{
    IdRow, OutboxClaim, OutboxFail, OutboxInsert, OutboxRow, OutboxState, RemoteKey, StorageError,
    StorageTx,
};

#[derive(Clone, Debug)]
struct MemRow {
    seq_id: u64,
    target_kind: u16,
    target_local: u64,
    op_kind: u16,
    payload: Vec<u8>,
    created_at_ms: u64,
    lease_until_ms: u64,
    next_retry_at_ms: u64,
    attempts: u8,
    status: u8,
    claimable: bool,
}

/// In-memory outbox used by deterministic F-018 scenarios on every target.
#[derive(Clone, Debug, Default)]
pub struct MemOutbox {
    rows: Vec<MemRow>,
    next_seq: u64,
}

impl MemOutbox {
    pub fn attempts(&self, seq_id: u64) -> Option<u8> {
        self.rows
            .iter()
            .find(|row| row.seq_id == seq_id)
            .map(|row| row.attempts)
    }

    pub fn status(&self, seq_id: u64) -> Option<u8> {
        self.rows
            .iter()
            .find(|row| row.seq_id == seq_id)
            .map(|row| row.status)
    }

    pub fn next_retry_at_ms(&self, seq_id: u64) -> Option<u64> {
        self.rows
            .iter()
            .find(|row| row.seq_id == seq_id)
            .map(|row| row.next_retry_at_ms)
    }

    pub fn failed_count(&self) -> usize {
        self.rows.iter().filter(|row| row.status == 3).count()
    }

    fn reconcile(&mut self, now_ms: u64) {
        for row in &mut self.rows {
            if row.status == 1 && row.lease_until_ms <= now_ms {
                row.status = 0;
                row.lease_until_ms = 0;
            }
            if row.status == 0 {
                row.claimable = row.next_retry_at_ms <= now_ms;
            } else {
                row.claimable = false;
            }
        }
    }
}

impl yomi_storage::IdWrite for MemOutbox {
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
}

impl StorageTx for MemOutbox {
    fn put_entity(&mut self, _kind: u16, _local: u64, _bytes: &[u8]) -> Result<(), StorageError> {
        Ok(())
    }

    fn entity_bytes(&mut self, _kind: u16, _local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(None)
    }

    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        self.next_seq = self.next_seq.saturating_add(1);
        self.rows.push(MemRow {
            seq_id: self.next_seq,
            target_kind: row.target_kind,
            target_local: row.target_local,
            op_kind: row.op_kind,
            payload: row.payload.to_vec(),
            created_at_ms: row.now_ms,
            lease_until_ms: 0,
            next_retry_at_ms: row.now_ms,
            attempts: 0,
            status: 0,
            claimable: true,
        });
        Ok(self.next_seq)
    }

    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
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

    fn outbox_state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        Ok(self
            .rows
            .iter()
            .find(|row| row.seq_id == seq_id)
            .map(state_of))
    }

    fn claim_outbox(
        &mut self,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError> {
        self.reconcile(now_ms);
        let Some(index) = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.claimable)
            .min_by_key(|(_, row)| (row.created_at_ms, row.seq_id))
            .map(|(index, _)| index)
        else {
            return Ok(None);
        };
        let lease_until_ms = now_ms.saturating_add(lease_ms);
        self.rows[index].status = 1;
        self.rows[index].claimable = false;
        self.rows[index].lease_until_ms = lease_until_ms;
        let row = &self.rows[index];
        Ok(Some(OutboxClaim {
            state: state_of(row),
            payload: row.payload.clone(),
        }))
    }

    fn fail_outbox(&mut self, fail: &OutboxFail) -> Result<(), StorageError> {
        let Some(row) = self.rows.iter_mut().find(|row| row.seq_id == fail.seq_id) else {
            return Err(StorageError::Constraint);
        };
        if row.status != 1 {
            return Err(StorageError::Constraint);
        }
        row.status = fail.status;
        row.attempts = fail.attempts;
        row.next_retry_at_ms = fail.next_retry_at_ms;
        row.claimable = fail.claimable;
        row.lease_until_ms = 0;
        Ok(())
    }

    fn prune_outbox_dead_letter(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError> {
        let cutoff = now_ms.saturating_sub(max_age_ms);
        let before = self.rows.len();
        self.rows
            .retain(|row| !(row.status == 3 && row.created_at_ms <= cutoff));
        let mut pruned = before - self.rows.len();
        let mut failed: Vec<(u64, u64)> = self
            .rows
            .iter()
            .filter(|row| row.status == 3)
            .map(|row| (row.created_at_ms, row.seq_id))
            .collect();
        failed.sort_unstable();
        let extra = failed.len().saturating_sub(max_rows);
        if extra > 0 {
            let drop: Vec<u64> = failed.into_iter().take(extra).map(|(_, seq)| seq).collect();
            self.rows.retain(|row| !drop.contains(&row.seq_id));
            pruned += extra;
        }
        Ok(pruned)
    }
}

fn state_of(row: &MemRow) -> OutboxState {
    OutboxState {
        seq_id: row.seq_id,
        target_kind: row.target_kind,
        target_local: row.target_local,
        waiting_kind: None,
        waiting_local: None,
        created_at_ms: row.created_at_ms,
        lease_until_ms: row.lease_until_ms,
        next_retry_at_ms: row.next_retry_at_ms,
        attempts: row.attempts,
        status: row.status,
        claimable: row.claimable,
    }
}
