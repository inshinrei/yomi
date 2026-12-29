use yomi_id::{
    BindOutcome, CodecBoundary, EdgeSession, EncodeLease, EntityKind, HighWater, IdEdge, LocalId,
    PersistError, abort_edge, drive_edge,
};
use yomi_storage::{StorageError, StoragePort, StorageTx};

use crate::{OutboxWaits, OutboxWorker};

/// Codec-edge work plus domain writes in one `write_tx`.
pub struct EdgeBody<'r, 'e, 't> {
    session: &'r mut EdgeSession<'e, OutboxWaits<'t>>,
}

impl EdgeBody<'_, '_, '_> {
    pub fn tx(&mut self) -> &mut dyn StorageTx {
        self.session.tx().tx_mut()
    }

    pub fn worker(&mut self) -> &mut OutboxWorker {
        self.session.tx().worker_mut()
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        self.session.mint_local(kind)
    }

    pub fn claim_next(
        &mut self,
        now_ms: u64,
        online: bool,
    ) -> Result<Option<(crate::OutboxEntryMeta, alloc::vec::Vec<u8>, u64)>, PersistError> {
        self.session
            .tx()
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
        self.session
            .bind_ack::<C, (), _>(kind, optimistic, ack, prefer_visible)
    }

    pub fn decode<C: CodecBoundary>(
        &mut self,
        raw: &[u8],
    ) -> Result<C::DomainPayload, PersistError> {
        self.session.decode::<C>(raw)
    }

    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        self.session.encode_claimed::<C>(seq_id, lease_gen, payload)
    }
}

struct StoreMark<'a, S> {
    store: &'a S,
}

impl<S: StoragePort> HighWater for StoreMark<'_, S> {
    fn high_water(&mut self) -> Result<u64, PersistError> {
        self.store
            .read_tx(|rx| rx.id_high_water())
            .map_err(yomi_storage::map_err)
    }
}

/// Open an edge from the store's persisted high-water mark.
pub fn open_edge<S: StoragePort>(store: &S) -> Result<IdEdge, StorageError> {
    IdEdge::open(&mut StoreMark { store }).map_err(yomi_storage::persist_err)
}

/// Run codec-edge work in `write_tx`. On failure, memory and worker state
/// roll back once, and `next_local` stays at or above every local already handed out.
pub fn edge_commit<S, R>(
    store: &mut S,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    now_ms: u64,
    body: impl FnOnce(&mut EdgeBody<'_, '_, '_>) -> Result<R, PersistError>,
) -> Result<R, StorageError>
where
    S: StoragePort,
{
    let flight = worker.in_flight_seq();
    let pruned = worker.count(yomi_prim::Counter::DeadLetterPruned);
    let result = store.write_tx(|tx| {
        let mut waits = OutboxWaits::new(worker, tx, now_ms);
        drive_edge(edge, &mut waits, |session| {
            let mut body_cx = EdgeBody { session };
            body(&mut body_cx)
        })
        .map_err(yomi_storage::persist_err)
    });
    if result.is_err() {
        abort_edge(edge);
        worker.restore_tx_state(flight, pruned);
    }
    result
}
