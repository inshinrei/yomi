use yomi_storage::{OutboxState, StorageError};

use super::outbox_mem::{MemOutbox, MemRow};

impl MemOutbox {
    pub(crate) fn canon(&self, kind: u16, local: u64) -> Result<u64, StorageError> {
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

    pub(crate) fn acked_local(&self, kind: u16, local: u64) -> Result<bool, StorageError> {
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

    pub(crate) fn evict_markers(&mut self) {
        if (self.markers.len() as u64) <= yomi_storage::ACK_MARKER_RETENTION {
            return;
        }
        self.markers.retain(|marker| {
            !self
                .ids
                .iter()
                .any(|row| row.kind == marker.0 && row.local == marker.1)
        });
        let extra = (self.markers.len() as u64).saturating_sub(yomi_storage::ACK_MARKER_RETENTION);
        if extra == 0 {
            return;
        }
        let pins: Vec<(u16, u64)> = self
            .rows
            .iter()
            .filter(|row| row.status != 3)
            .map(|row| (row.target_kind, row.target_local))
            .collect();
        let mut ordered = self.markers.clone();
        ordered.sort_by_key(|marker| marker.3);
        let mut drop = Vec::new();
        for marker in ordered {
            if drop.len() as u64 >= extra {
                break;
            }
            if pins.contains(&(marker.0, marker.1)) {
                continue;
            }
            drop.push((marker.0, marker.1));
        }
        self.markers
            .retain(|marker| !drop.contains(&(marker.0, marker.1)));
    }
}

pub(crate) fn state_of(row: &MemRow) -> OutboxState {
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
