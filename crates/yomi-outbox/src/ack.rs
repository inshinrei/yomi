use yomi_storage::{ACK_MARKER_MAX_BYTES, LeaseWrite, StorageError, StorageTx};

use crate::{LeaseOutcome, OutboxEntryMeta, OutboxWorker};

impl OutboxWorker {
    /// True when the target already has a persisted remote or ack marker.
    /// Follows one alias hop. A chained alias is `Constraint`.
    pub fn is_already_acked(
        &self,
        tx: &mut dyn StorageTx,
        meta: OutboxEntryMeta,
    ) -> Result<bool, StorageError> {
        let target = meta.target();
        tx.target_acked(target.kind.0, target.local_raw)
    }

    /// Finish a leased row. Requires `lease_gen`; a stale or missing row is `Stale`.
    /// Deletes the row first, then writes `ack_marker` under the canonical target.
    /// A marker is stored for any op; the pre-send skip still applies only when
    /// the codec marks the op as a create.
    pub fn complete_ack(
        &mut self,
        tx: &mut dyn StorageTx,
        seq_id: u64,
        lease_gen: u64,
        ack_marker: Option<&str>,
    ) -> Result<LeaseOutcome, StorageError> {
        let Some(state) = tx.outbox_state(seq_id)? else {
            return Ok(LeaseOutcome::Stale);
        };
        if state.status != crate::OutboxStatus::Leased as u8 || state.lease_gen != lease_gen {
            return Ok(LeaseOutcome::Stale);
        }
        if let Some(marker) = ack_marker
            && marker.len() > ACK_MARKER_MAX_BYTES
        {
            return Err(StorageError::Constraint);
        }
        let canonical = tx.canonical_local(state.target_kind, state.target_local)?;
        match tx.complete_outbox(seq_id, lease_gen)? {
            LeaseWrite::Stale => Ok(LeaseOutcome::Stale),
            LeaseWrite::Applied => {
                if let Some(marker) = ack_marker {
                    tx.put_ack_marker(state.target_kind, canonical, marker)?;
                }
                if self.in_flight_seq() == seq_id {
                    self.clear_in_flight();
                }
                Ok(LeaseOutcome::Applied)
            }
        }
    }
}
