use yomi_storage::{
    IdRow, LeaseWrite, OUTBOX_RECONCILE_BATCH, OutboxClaim, OutboxFail, OutboxInsert, OutboxRow,
    OutboxState, RemoteKey, StorageError, StorageTx,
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
    failed_at_ms: u64,
    lease_gen: u64,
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
        self.row(seq_id).map(|row| row.attempts)
    }

    pub fn status(&self, seq_id: u64) -> Option<u8> {
        self.row(seq_id).map(|row| row.status)
    }

    pub fn next_retry_at_ms(&self, seq_id: u64) -> Option<u64> {
        self.row(seq_id).map(|row| row.next_retry_at_ms)
    }

    pub fn lease_gen(&self, seq_id: u64) -> Option<u64> {
        self.row(seq_id).map(|row| row.lease_gen)
    }

    pub fn failed_at_ms(&self, seq_id: u64) -> Option<u64> {
        self.row(seq_id).map(|row| row.failed_at_ms)
    }

    pub fn claimable(&self, seq_id: u64) -> Option<bool> {
        self.row(seq_id).map(|row| row.claimable)
    }

    pub fn failed_count(&self) -> usize {
        self.rows.iter().filter(|row| row.status == 3).count()
    }

    fn row(&self, seq_id: u64) -> Option<&MemRow> {
        self.rows.iter().find(|row| row.seq_id == seq_id)
    }

    fn reconcile(&mut self, now_ms: u64) {
        let mut demoted = 0;
        for row in &mut self.rows {
            if demoted >= OUTBOX_RECONCILE_BATCH {
                break;
            }
            if row.status == 0 && row.claimable && row.next_retry_at_ms > now_ms {
                row.claimable = false;
                demoted += 1;
            }
        }
        let mut writes = 0;
        while writes < OUTBOX_RECONCILE_BATCH {
            let due = self
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    row.status == 0 && !row.claimable && row.next_retry_at_ms <= now_ms
                })
                .min_by_key(|(_, row)| (row.created_at_ms, row.seq_id))
                .map(|(index, _)| index);
            let expired = self
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.status == 1 && row.lease_until_ms <= now_ms)
                .min_by_key(|(_, row)| (row.created_at_ms, row.seq_id))
                .map(|(index, _)| index);
            let pick = match (due, expired) {
                (None, None) => break,
                (Some(due), None) => due,
                (None, Some(lease)) => lease,
                (Some(due), Some(lease)) => {
                    let due_key = (self.rows[due].created_at_ms, self.rows[due].seq_id);
                    let lease_key = (self.rows[lease].created_at_ms, self.rows[lease].seq_id);
                    if due_key <= lease_key { due } else { lease }
                }
            };
            let head = self
                .rows
                .iter()
                .filter(|row| row.status == 0 && row.claimable && row.next_retry_at_ms <= now_ms)
                .map(|row| (row.created_at_ms, row.seq_id))
                .min();
            let unready = (self.rows[pick].created_at_ms, self.rows[pick].seq_id);
            if head.is_some_and(|head| head <= unready) {
                break;
            }
            if self.rows[pick].status == 1 {
                self.rows[pick].status = 0;
                self.rows[pick].lease_until_ms = 0;
            }
            self.rows[pick].claimable = self.rows[pick].next_retry_at_ms <= now_ms;
            writes += 1;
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
            failed_at_ms: 0,
            lease_gen: 0,
            attempts: 0,
            status: 0,
            claimable: true,
        });
        Ok(self.next_seq)
    }

    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        Ok(self.row(seq_id).map(|row| OutboxRow {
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
        Ok(self.row(seq_id).map(state_of))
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
            .filter(|(_, row)| row.claimable && row.status == 0 && row.next_retry_at_ms <= now_ms)
            .min_by_key(|(_, row)| (row.created_at_ms, row.seq_id))
            .map(|(index, _)| index)
        else {
            return Ok(None);
        };
        let lease_until_ms = now_ms.saturating_add(lease_ms);
        self.rows[index].status = 1;
        self.rows[index].claimable = false;
        self.rows[index].lease_until_ms = lease_until_ms;
        self.rows[index].lease_gen = self.rows[index].lease_gen.saturating_add(1);
        let row = &self.rows[index];
        Ok(Some(OutboxClaim {
            state: state_of(row),
            payload: row.payload.clone(),
        }))
    }

    fn fail_outbox(&mut self, fail: &OutboxFail) -> Result<LeaseWrite, StorageError> {
        let Some(row) = self.rows.iter_mut().find(|row| row.seq_id == fail.seq_id) else {
            return Ok(LeaseWrite::Stale);
        };
        if row.status != 1 || row.lease_gen != fail.lease_gen {
            return Ok(LeaseWrite::Stale);
        }
        row.status = fail.status;
        row.attempts = fail.attempts;
        row.next_retry_at_ms = fail.next_retry_at_ms;
        row.claimable = fail.claimable && fail.status == 0;
        row.lease_until_ms = 0;
        row.failed_at_ms = fail.failed_at_ms;
        Ok(LeaseWrite::Applied)
    }

    fn rearm_outbox(&mut self, seq_id: u64, now_ms: u64, leased: bool) -> Result<(), StorageError> {
        let row = self
            .rows
            .iter_mut()
            .find(|row| row.seq_id == seq_id)
            .ok_or(StorageError::Constraint)?;
        if leased {
            row.status = 1;
            row.claimable = false;
            row.lease_until_ms = now_ms;
        } else {
            row.status = 0;
            row.claimable = false;
            row.lease_until_ms = 0;
            row.next_retry_at_ms = now_ms;
        }
        Ok(())
    }

    fn prune_outbox_dead_letter(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError> {
        let before = self.rows.len();
        if now_ms >= max_age_ms {
            let cutoff = now_ms - max_age_ms;
            self.rows
                .retain(|row| !(row.status == 3 && row.failed_at_ms <= cutoff));
        }
        let mut pruned = before - self.rows.len();
        let mut failed: Vec<(u64, u64)> = self
            .rows
            .iter()
            .filter(|row| row.status == 3)
            .map(|row| (row.failed_at_ms, row.seq_id))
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
        lease_gen: row.lease_gen,
        failed_at_ms: row.failed_at_ms,
    }
}
