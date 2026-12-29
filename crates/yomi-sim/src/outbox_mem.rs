use yomi_storage::{
    ACK_MARKER_MAX_BYTES, IdRow, LeaseWrite, OutboxClaim, OutboxFail, OutboxInsert, OutboxPark,
    OutboxRow, OutboxState, StorageError, StorageTx,
};

#[derive(Clone, Debug)]
pub(crate) struct MemRow {
    pub(crate) seq_id: u64,
    pub(crate) target_kind: u16,
    pub(crate) target_local: u64,
    pub(crate) waiting_kind: Option<u16>,
    pub(crate) waiting_local: Option<u64>,
    pub(crate) op_kind: u16,
    pub(crate) payload: Vec<u8>,
    pub(crate) created_at_ms: u64,
    pub(crate) lease_until_ms: u64,
    pub(crate) next_retry_at_ms: u64,
    pub(crate) failed_at_ms: u64,
    pub(crate) lease_gen: u64,
    pub(crate) attempts: u8,
    pub(crate) status: u8,
    pub(crate) claimable: bool,
}

/// In-memory outbox used by deterministic F-018 scenarios on every target.
#[derive(Clone, Debug, Default)]
pub struct MemOutbox {
    pub(crate) rows: Vec<MemRow>,
    pub(crate) ids: Vec<IdRow>,
    pub(crate) aliases: Vec<(u16, u64, u64, u64)>,
    next_seq: u64,
    pub(crate) high: u64,
    pub(crate) alias_ord: u64,
    pub(crate) marker_ord: u64,
    pub(crate) markers: Vec<(u16, u64, String, u64)>,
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

    pub fn waiting_on(&self, seq_id: u64) -> Option<(u16, u64)> {
        self.row(seq_id).and_then(|row| {
            if row.status == 2 {
                Some((row.waiting_kind?, row.waiting_local?))
            } else {
                None
            }
        })
    }

    pub fn failed_count(&self) -> usize {
        self.rows.iter().filter(|row| row.status == 3).count()
    }

    fn row(&self, seq_id: u64) -> Option<&MemRow> {
        self.rows.iter().find(|row| row.seq_id == seq_id)
    }

    fn reconcile(&mut self, now_ms: u64) {
        for row in &mut self.rows {
            if row.status == 0 && row.claimable && row.next_retry_at_ms > now_ms {
                row.claimable = false;
            }
            if row.status == 0 && !row.claimable && row.next_retry_at_ms <= now_ms {
                row.claimable = true;
            }
            if row.status == 1 && row.lease_until_ms <= now_ms {
                row.status = 0;
                row.lease_until_ms = 0;
                row.claimable = row.next_retry_at_ms <= now_ms;
            }
        }
    }
}

pub(crate) fn mem_high_water(store: &MemOutbox) -> u64 {
    let mut high = 0u64;
    for row in &store.ids {
        high = high.max(row.local);
    }
    for alias in &store.aliases {
        high = high.max(alias.1).max(alias.2);
    }
    high = high.max(store.high);
    high
}

impl StorageTx for MemOutbox {
    fn put_entity(&mut self, _kind: u16, local: u64, _bytes: &[u8]) -> Result<(), StorageError> {
        self.high = self.high.max(local);
        Ok(())
    }

    fn entity_bytes(&mut self, _kind: u16, _local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(None)
    }

    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        self.high = self.high.max(row.target_local);
        self.next_seq = self.next_seq.saturating_add(1);
        self.rows.push(MemRow {
            seq_id: self.next_seq,
            target_kind: row.target_kind,
            target_local: row.target_local,
            waiting_kind: None,
            waiting_local: None,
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
        row.waiting_kind = None;
        row.waiting_local = None;
        Ok(LeaseWrite::Applied)
    }

    fn park_outbox(&mut self, park: &OutboxPark) -> Result<LeaseWrite, StorageError> {
        let Some(row) = self.rows.iter_mut().find(|row| row.seq_id == park.seq_id) else {
            return Ok(LeaseWrite::Stale);
        };
        if row.status != 1 || row.lease_gen != park.lease_gen {
            return Ok(LeaseWrite::Stale);
        }
        match (park.waiting_kind, park.waiting_local) {
            (Some(kind), Some(local)) => {
                row.status = 2;
                row.claimable = false;
                row.lease_until_ms = 0;
                row.waiting_kind = Some(kind);
                row.waiting_local = Some(local);
            }
            (None, None) => {
                row.status = 0;
                row.claimable = true;
                row.lease_until_ms = 0;
                row.waiting_kind = None;
                row.waiting_local = None;
            }
            _ => return Err(StorageError::Constraint),
        }
        Ok(LeaseWrite::Applied)
    }

    fn wake_outbox(
        &mut self,
        waiting_kind: u16,
        waiting_local: u64,
    ) -> Result<usize, StorageError> {
        let mut woke = 0usize;
        for row in &mut self.rows {
            if row.status == 2
                && row.waiting_kind == Some(waiting_kind)
                && row.waiting_local == Some(waiting_local)
            {
                row.status = 0;
                row.claimable = true;
                row.lease_until_ms = 0;
                row.waiting_kind = None;
                row.waiting_local = None;
                woke += 1;
            }
        }
        Ok(woke)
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

    fn put_ack_marker(&mut self, kind: u16, local: u64, marker: &str) -> Result<(), StorageError> {
        if marker.len() > ACK_MARKER_MAX_BYTES {
            return Err(StorageError::Constraint);
        }
        if self
            .ids
            .iter()
            .any(|row| row.kind == kind && row.local == local)
        {
            return Ok(());
        }
        if let Some(slot) = self
            .markers
            .iter_mut()
            .find(|have| have.0 == kind && have.1 == local)
        {
            slot.2 = marker.to_string();
        } else {
            self.marker_ord = self.marker_ord.saturating_add(1);
            self.markers
                .push((kind, local, marker.to_string(), self.marker_ord));
        }
        self.evict_markers();
        Ok(())
    }

    fn complete_outbox(&mut self, seq_id: u64, lease_gen: u64) -> Result<LeaseWrite, StorageError> {
        let Some(index) = self.rows.iter().position(|row| row.seq_id == seq_id) else {
            return Ok(LeaseWrite::Stale);
        };
        if self.rows[index].status != 1 || self.rows[index].lease_gen != lease_gen {
            return Ok(LeaseWrite::Stale);
        }
        self.rows.remove(index);
        Ok(LeaseWrite::Applied)
    }

    fn lease_ack(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
    ) -> Result<Option<yomi_storage::LeaseAck>, StorageError> {
        let Some(row) = self.rows.iter().find(|row| row.seq_id == seq_id) else {
            return Ok(None);
        };
        let acked = self.acked_local(row.target_kind, row.target_local)?;
        Ok(Some(yomi_storage::LeaseAck {
            held: row.status == 1 && row.lease_gen == lease_gen,
            op_kind: row.op_kind,
            target_local: row.target_local,
            acked,
        }))
    }
}

impl MemOutbox {
    pub(crate) fn retarget_ack_marker(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError> {
        if let Some(marker) = self
            .markers
            .iter()
            .find(|marker| marker.0 == kind && marker.1 == dropped)
            .map(|marker| (marker.2.clone(), marker.3))
            && !self
                .markers
                .iter()
                .any(|marker| marker.0 == kind && marker.1 == winner)
        {
            self.markers.push((kind, winner, marker.0, marker.1));
        }
        self.markers
            .retain(|marker| !(marker.0 == kind && marker.1 == dropped));
        if self
            .ids
            .iter()
            .any(|row| row.kind == kind && row.local == winner)
        {
            self.markers
                .retain(|marker| !(marker.0 == kind && marker.1 == winner));
        }
        Ok(())
    }
}

impl MemOutbox {
    fn canon(&self, kind: u16, local: u64) -> Result<u64, StorageError> {
        let Some(winner) = self
            .aliases
            .iter()
            .find(|alias| alias.0 == kind && alias.1 == local)
            .map(|alias| alias.2)
        else {
            return Ok(local);
        };
        if self
            .aliases
            .iter()
            .any(|alias| alias.0 == kind && alias.1 == winner)
        {
            return Err(StorageError::Constraint);
        }
        Ok(winner)
    }

    fn acked_local(&self, kind: u16, local: u64) -> Result<bool, StorageError> {
        let canonical = self.canon(kind, local)?;
        let bound = self
            .ids
            .iter()
            .any(|row| row.kind == kind && (row.local == local || row.local == canonical));
        let marked = self
            .markers
            .iter()
            .any(|marker| marker.0 == kind && (marker.1 == local || marker.1 == canonical));
        Ok(bound || marked)
    }

    fn evict_markers(&mut self) {
        let extra = (self.markers.len() as u64).saturating_sub(yomi_storage::ACK_MARKER_RETENTION);
        if extra == 0 {
            return;
        }
        let mut ordered = self.markers.clone();
        ordered.sort_by_key(|marker| marker.3);
        let mut drop = Vec::new();
        for marker in ordered {
            if drop.len() as u64 >= extra {
                break;
            }
            if self.marker_pinned(marker.0, marker.1) {
                continue;
            }
            drop.push((marker.0, marker.1));
        }
        self.markers
            .retain(|marker| !drop.contains(&(marker.0, marker.1)));
    }

    fn marker_pinned(&self, kind: u16, local: u64) -> bool {
        self.rows.iter().any(|row| {
            if row.status == 3 {
                return false;
            }
            let target = self
                .canon(row.target_kind, row.target_local)
                .unwrap_or(row.target_local);
            (row.target_kind == kind && (row.target_local == local || target == local))
                || (row.waiting_kind == Some(kind) && row.waiting_local == Some(local))
        })
    }
}

fn state_of(row: &MemRow) -> OutboxState {
    OutboxState {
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
    }
}
