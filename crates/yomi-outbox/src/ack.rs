use yomi_id::{EntityKey, IdMap};
use yomi_storage::{ACK_MARKER_MAX_BYTES, LeaseWrite, StorageError, StorageTx};

use crate::{LeaseOutcome, OutboxEntryMeta, OutboxStatus, OutboxWorker};

/// Create-style op. The persisted-remote / ack-marker skip applies only to this kind.
pub const CREATE_OP_KIND: u16 = 1;

/// Pure skip decision: only a create whose target is already acked is skipped.
pub const fn skip_create(op_kind: u16, acked: bool) -> bool {
    op_kind == CREATE_OP_KIND && acked
}

impl OutboxWorker {
    /// Crash-after-HTTP-200 guard. True when the create target already has a
    /// persisted remote or ack marker. Follows aliases so a cold `IdMap` after
    /// restart still sees the bound winner. Storage errors propagate.
    pub fn is_already_acked(
        &self,
        ids: &IdMap,
        tx: &mut dyn StorageTx,
        meta: OutboxEntryMeta,
    ) -> Result<bool, StorageError> {
        if meta.op_kind() != CREATE_OP_KIND {
            return Ok(false);
        }
        let target = meta.target();
        let canonical = canonical_target(tx, target)?;
        if ids.has_bound(target.kind, target.local_raw)
            || ids.has_bound(canonical.kind, canonical.local_raw)
        {
            return Ok(true);
        }
        if tx.id_by_local(target.kind.0, target.local_raw)?.is_some()
            || tx
                .id_by_local(canonical.kind.0, canonical.local_raw)?
                .is_some()
        {
            return Ok(true);
        }
        Ok(tx.ack_marker(target.kind.0, target.local_raw)?.is_some()
            || tx
                .ack_marker(canonical.kind.0, canonical.local_raw)?
                .is_some())
    }

    /// Finish a leased row. Requires `lease_gen`; a stale ack changes 0 rows.
    /// Deletes the outbox row and, when `ack_marker` is `Some`, writes the
    /// marker under the claimed target so a later pre-send check still sees it.
    pub fn complete_ack(
        &mut self,
        tx: &mut dyn StorageTx,
        seq_id: u64,
        lease_gen: u64,
        ack_marker: Option<&str>,
    ) -> Result<LeaseOutcome, StorageError> {
        let state = tx.outbox_state(seq_id)?.ok_or(StorageError::Constraint)?;
        if state.status != OutboxStatus::Leased as u8 || state.lease_gen != lease_gen {
            return Ok(LeaseOutcome::Stale);
        }
        if let Some(marker) = ack_marker {
            if marker.len() > ACK_MARKER_MAX_BYTES {
                return Err(StorageError::Constraint);
            }
            tx.put_ack_marker(state.target_kind, state.target_local, marker)?;
        }
        match tx.complete_outbox(seq_id, lease_gen)? {
            LeaseWrite::Stale => Ok(LeaseOutcome::Stale),
            LeaseWrite::Applied => {
                if self.in_flight_seq() == seq_id {
                    self.clear_in_flight();
                }
                Ok(LeaseOutcome::Applied)
            }
        }
    }
}

fn canonical_target(tx: &mut dyn StorageTx, target: EntityKey) -> Result<EntityKey, StorageError> {
    let Some(winner) = tx.alias_winner(target.kind.0, target.local_raw)? else {
        return Ok(target);
    };
    if tx.alias_winner(target.kind.0, winner)?.is_some() {
        return Err(StorageError::Constraint);
    }
    Ok(EntityKey {
        kind: target.kind,
        local_raw: winner,
    })
}
