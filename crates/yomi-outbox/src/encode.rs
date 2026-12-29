use yomi_id::{CodecBoundary, CodecCap, IdMap};
use yomi_storage::{StorageError, StorageTx};

use crate::bind::hydrate_local_tx;
use crate::{LeaseOutcome, OutboxWorker};

/// Cap and map used by encode and bind.
pub struct IdCtx<'a> {
    pub cap: &'a CodecCap,
    pub ids: &'a mut IdMap,
}

/// Result of encoding a claimed lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodeLease<W> {
    Ready(W),
    Parked,
    Requeued,
    Stale,
}

impl OutboxWorker {
    /// Encode a claimed payload. Hydrate each `PendingRemote` dep at most once.
    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        tx: &mut dyn StorageTx,
        ctx: &mut IdCtx<'_>,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
        now_ms: u64,
    ) -> Result<EncodeLease<C::WireBytes>, StorageError> {
        let mut seen = alloc::vec::Vec::new();
        loop {
            match C::encode_outbound(ctx.cap, ctx.ids, payload) {
                Ok(wire) => {
                    let state = tx.outbox_state(seq_id)?.ok_or(StorageError::Constraint)?;
                    if state.status != crate::OutboxStatus::Leased as u8
                        || state.lease_gen != lease_gen
                    {
                        return Ok(EncodeLease::Stale);
                    }
                    return Ok(EncodeLease::Ready(wire));
                }
                Err(yomi_id::EncodeWait::PendingRemote(dep)) => {
                    if !seen.contains(&dep) {
                        seen.push(dep);
                        if hydrate_local_tx(ctx.ids, ctx.cap, tx, dep.kind, dep.local_raw).is_ok()
                            && ctx
                                .ids
                                .require_remote(
                                    ctx.cap,
                                    dep.kind,
                                    yomi_id::LocalId::<()>::from_raw(dep.local_raw),
                                )
                                .is_ok()
                        {
                            continue;
                        }
                    }
                    return match self.park_waiting_remote(tx, seq_id, lease_gen, dep, now_ms)? {
                        LeaseOutcome::Stale => Ok(EncodeLease::Stale),
                        LeaseOutcome::Applied => {
                            let state = tx.outbox_state(seq_id)?.ok_or(StorageError::Constraint)?;
                            if state.status == crate::OutboxStatus::Pending as u8 {
                                Ok(EncodeLease::Requeued)
                            } else {
                                Ok(EncodeLease::Parked)
                            }
                        }
                    };
                }
            }
        }
    }
}
