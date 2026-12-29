use yomi_id::{CodecBoundary, CodecCap, EntityKey, IdMap, LocalId};
use yomi_storage::{StorageError, StorageTx};

use crate::bind::parts_from_row;
use crate::{LeaseOutcome, OutboxWorker};

/// Result of encoding a claimed lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodeLease<W> {
    Ready(W),
    Parked,
    Stale,
}

impl OutboxWorker {
    /// Encode a claimed payload. On `PendingRemote`, hydrate the dep from
    /// persisted `id_map` / aliases and retry. Park only when storage has
    /// no binding. A bound-but-cold dep must not requeue into a busy loop.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        tx: &mut dyn StorageTx,
        cap: &CodecCap,
        ids: &mut IdMap,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
        now_ms: u64,
    ) -> Result<EncodeLease<C::WireBytes>, StorageError> {
        let mut hops = 0u8;
        loop {
            match C::encode_outbound(cap, ids, payload) {
                Ok(wire) => return Ok(EncodeLease::Ready(wire)),
                Err(yomi_id::EncodeWait::PendingRemote(dep)) => {
                    if hops < 8 && hydrate_dep(tx, cap, ids, dep)? {
                        hops = hops.saturating_add(1);
                        continue;
                    }
                    return match self.park_waiting_remote(tx, seq_id, lease_gen, dep, now_ms)? {
                        LeaseOutcome::Applied => Ok(EncodeLease::Parked),
                        LeaseOutcome::Stale => Ok(EncodeLease::Stale),
                    };
                }
            }
        }
    }
}

fn hydrate_dep(
    tx: &mut dyn StorageTx,
    cap: &CodecCap,
    ids: &mut IdMap,
    dep: EntityKey,
) -> Result<bool, StorageError> {
    let mut local = dep.local_raw;
    let mut hops = 0u8;
    let _ = ids.admit_issued(cap, local);
    while hops < 8 {
        let Some(winner) = tx.alias_winner(dep.kind.0, local)? else {
            break;
        };
        let _ = ids.admit_issued(cap, winner);
        if !ids.hydrate_alias(cap, dep.kind, local, winner) {
            return Ok(false);
        }
        local = winner;
        hops = hops.saturating_add(1);
    }
    let Some(row) = tx.id_by_local(dep.kind.0, local)? else {
        return Ok(false);
    };
    let parts = parts_from_row(&row);
    let Some(remote) = cap.remote_from_parts::<()>(&parts) else {
        return Err(StorageError::Corrupt);
    };
    let _ = ids.admit_issued(cap, local);
    if !ids.hydrate_remote(cap, dep.kind, LocalId::from_raw(local), remote) {
        return Err(StorageError::Constraint);
    }
    Ok(true)
}

/// Reload bound pairs is left to the host; this reloads one dep after rollback.
pub fn reload_dep(
    tx: &mut dyn StorageTx,
    cap: &CodecCap,
    ids: &mut IdMap,
    dep: EntityKey,
) -> Result<bool, StorageError> {
    hydrate_dep(tx, cap, ids, dep)
}
