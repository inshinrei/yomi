use yomi_id::{
    BindOutcome, CodecBoundary, EncodeLease, EntityKind, HighWater, IdEdge, LocalId, PersistError,
    drive_edge, rollback_edge,
};
use yomi_storage::{StorageError, StoragePort, StorageTx};

use crate::{OutboxWaits, OutboxWorker};

/// Codec-edge work plus domain writes in one `write_tx`.
pub struct EdgeBody<'a> {
    edge: &'a mut IdEdge,
    waits: OutboxWaits<'a>,
}

impl EdgeBody<'_> {
    pub fn tx(&mut self) -> &mut dyn StorageTx {
        self.waits.tx_mut()
    }

    pub fn worker(&mut self) -> &mut OutboxWorker {
        self.waits.worker_mut()
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        self.edge.mint_local(kind)
    }

    pub fn claim_next(
        &mut self,
        now_ms: u64,
        online: bool,
    ) -> Result<Option<(crate::OutboxEntryMeta, alloc::vec::Vec<u8>, u64)>, PersistError> {
        self.waits
            .claim_next(now_ms, online)
            .map_err(yomi_storage::map_err)
    }

    pub fn bind_ack<C: CodecBoundary>(
        &mut self,
        kind: EntityKind,
        optimistic: LocalId<()>,
        ack: &[u8],
        prefer_visible: impl Fn(LocalId<()>, LocalId<()>) -> LocalId<()>,
    ) -> Result<BindOutcome<()>, PersistError> {
        drive_edge(self.edge, &mut self.waits, |session| {
            session.bind_ack::<C, (), _>(kind, optimistic, ack, prefer_visible)
        })
    }

    pub fn decode<C: CodecBoundary>(
        &mut self,
        raw: &[u8],
    ) -> Result<C::DomainPayload, PersistError> {
        drive_edge(self.edge, &mut self.waits, |session| {
            session.decode::<C>(raw)
        })
    }

    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        drive_edge(self.edge, &mut self.waits, |session| {
            session.encode_claimed::<C>(seq_id, lease_gen, payload)
        })
    }
}

struct StoreHigh<'a, S> {
    store: &'a S,
}

impl<S: StoragePort> HighWater for StoreHigh<'_, S> {
    fn read_high_water(&mut self) -> Result<u64, PersistError> {
        self.store
            .read_tx(|rx| rx.id_high_water())
            .map_err(yomi_storage::map_err)
    }
}

struct TxHigh<'a> {
    tx: &'a mut dyn StorageTx,
}

impl HighWater for TxHigh<'_> {
    fn read_high_water(&mut self) -> Result<u64, PersistError> {
        self.tx.id_high_water().map_err(yomi_storage::map_err)
    }
}

/// Open an edge from the store's persisted high-water mark.
pub fn open_edge<S: StoragePort>(store: &S) -> Result<IdEdge, StorageError> {
    IdEdge::open(&mut StoreHigh { store }).map_err(yomi_storage::persist_err)
}

/// Open an edge from a transaction's persisted high-water mark.
pub fn open_edge_tx(tx: &mut dyn StorageTx) -> Result<IdEdge, StorageError> {
    IdEdge::open(&mut TxHigh { tx }).map_err(yomi_storage::persist_err)
}

fn edge_in_tx<R>(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    edge: &mut IdEdge,
    now_ms: u64,
    body: impl FnOnce(&mut EdgeBody<'_>) -> Result<R, PersistError>,
) -> Result<R, StorageError> {
    let mut body_cx = EdgeBody {
        edge,
        waits: OutboxWaits::new(worker, tx, now_ms),
    };
    body(&mut body_cx).map_err(yomi_storage::persist_err)
}

fn abort_from_tx(tx: &mut dyn StorageTx, edge: &mut IdEdge) {
    rollback_edge(edge, &mut TxHigh { tx });
}

fn abort_edge<S: StoragePort>(store: &S, edge: &mut IdEdge) {
    rollback_edge(edge, &mut StoreHigh { store });
}

/// Run codec-edge work in an existing write_tx. Memory rolls back if the body fails.
pub fn edge_commit_tx<R>(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    edge: &mut IdEdge,
    now_ms: u64,
    body: impl FnOnce(&mut EdgeBody<'_>) -> Result<R, PersistError>,
) -> Result<R, StorageError> {
    let result = edge_in_tx(worker, tx, edge, now_ms, body);
    if result.is_err() {
        abort_from_tx(tx, edge);
    }
    result
}

/// Run codec-edge work in a tx that will not commit. Memory always rolls back.
pub fn edge_discard_tx<R>(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    edge: &mut IdEdge,
    now_ms: u64,
    body: impl FnOnce(&mut EdgeBody<'_>) -> Result<R, PersistError>,
) -> Result<R, StorageError> {
    let result = edge_in_tx(worker, tx, edge, now_ms, body);
    abort_from_tx(tx, edge);
    result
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
    let result = store.write_tx(|tx| edge_in_tx(worker, tx, edge, now_ms, body));
    if result.is_err() {
        abort_edge(store, edge);
    }
    result
}
