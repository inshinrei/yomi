use yomi_id::{BindOutcome, CodecBoundary, EncodeLease, EntityKind, IdEdge, LocalId, PersistError};
use yomi_storage::{StorageError, StoragePort, StorageTx};

use crate::{OutboxWaits, OutboxWorker};

/// Codec-edge work plus domain writes in one `write_tx`.
pub struct EdgeBody<'a> {
    edge: &'a mut IdEdge,
    waits: OutboxWaits<'a>,
}

impl EdgeBody<'_> {
    pub fn edge(&mut self) -> &mut IdEdge {
        self.edge
    }

    pub fn tx(&mut self) -> &mut dyn StorageTx {
        self.waits.tx_mut()
    }

    pub fn worker(&mut self) -> &mut OutboxWorker {
        self.waits.worker_mut()
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        self.edge.mint_local(kind)
    }

    pub fn bind_ack<C: CodecBoundary>(
        &mut self,
        kind: EntityKind,
        optimistic: LocalId<()>,
        ack: &[u8],
        prefer_visible: impl Fn(LocalId<()>, LocalId<()>) -> LocalId<()>,
    ) -> Result<BindOutcome<()>, PersistError> {
        self.edge
            .bind_ack_in_tx::<C, (), _>(&mut self.waits, kind, optimistic, ack, prefer_visible)
    }

    pub fn decode<C: CodecBoundary>(
        &mut self,
        raw: &[u8],
    ) -> Result<C::DomainPayload, PersistError> {
        self.edge.decode_in_tx::<C>(&mut self.waits, raw)
    }

    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        self.edge
            .encode_claimed::<C>(&mut self.waits, seq_id, lease_gen, payload)
    }
}

/// Run codec-edge work in `write_tx`. On failure, memory always rolls back
/// and `next_local` stays at or above every local already handed out.
pub fn edge_commit<S, R>(
    store: &mut S,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    now_ms: u64,
    body: impl FnOnce(&mut EdgeBody<'_>) -> Result<R, PersistError>,
) -> Result<R, StorageError>
where
    S: StoragePort,
{
    let result = store.write_tx(|tx| {
        let mut body_cx = EdgeBody {
            edge,
            waits: OutboxWaits::new(worker, tx, now_ms),
        };
        body_cx
            .edge
            .restore(&mut body_cx.waits)
            .map_err(yomi_storage::persist_err)?;
        body(&mut body_cx).map_err(yomi_storage::persist_err)
    });
    if result.is_err() {
        let high = store
            .read_tx(|rx| rx.id_high_water())
            .unwrap_or_else(|_| edge.next_local().saturating_sub(1));
        edge.abort(high);
    }
    result
}

pub fn abort_edge<S: StoragePort>(store: &S, edge: &mut IdEdge) -> Result<(), StorageError> {
    let high = store
        .read_tx(|rx| rx.id_high_water())
        .unwrap_or_else(|_| edge.next_local().saturating_sub(1));
    edge.abort(high);
    Ok(())
}
