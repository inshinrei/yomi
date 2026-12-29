use yomi_id::{
    BindOutcome, CodecBoundary, EdgeSession, EncodeLease, EntityKind, HighWater, IdEdge, LocalId,
    PersistError, abort_edge, drive_edge,
};
use yomi_storage::{StorageError, StoragePort, StorageTx};

use crate::{LeaseOutcome, OutboxWaits, OutboxWorker};

/// Codec-edge work plus domain writes in one `write_tx`.
pub struct EdgeBody<'r, 'e, 't> {
    session: &'r mut EdgeSession<'e, OutboxWaits<'t>>,
}

impl EdgeBody<'_, '_, '_> {
    pub fn tx(&mut self) -> &mut dyn StorageTx {
        self.session.tx().tx_mut()
    }

    pub fn with_worker<R>(
        &mut self,
        body: impl FnOnce(&mut OutboxWorker, &mut dyn StorageTx) -> R,
    ) -> R {
        let (worker, tx) = self.session.tx().worker_and_tx();
        body(worker, tx)
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        self.session.mint_local(kind)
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
        self.session.guarded(|session| {
            let lease = session
                .tx()
                .tx_mut()
                .lease_ack(seq_id, lease_gen)
                .map_err(yomi_storage::map_err)?;
            let Some(lease) = lease else {
                return Ok(EncodeLease::Stale);
            };
            if !lease.held {
                return Ok(EncodeLease::Stale);
            }
            let acked = {
                let (worker, _) = session.tx().worker_and_tx();
                worker.is_already_acked(lease)
            };
            if C::is_create_op(lease.op_kind) && acked {
                let outcome = {
                    let (worker, tx) = session.tx().worker_and_tx();
                    worker
                        .complete_ack(tx, seq_id, lease_gen, None)
                        .map_err(yomi_storage::map_err)?
                };
                return Ok(match outcome {
                    LeaseOutcome::Applied => EncodeLease::Acked,
                    LeaseOutcome::Stale => EncodeLease::Stale,
                });
            }
            session.encode_held::<C>(
                seq_id,
                lease_gen,
                payload,
                LocalId::from_raw(lease.target_local),
            )
        })
    }

    pub fn complete_ack(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        ack_marker: Option<&str>,
    ) -> Result<LeaseOutcome, PersistError> {
        self.session.guarded(|session| {
            let (worker, tx) = session.tx().worker_and_tx();
            worker
                .complete_ack(tx, seq_id, lease_gen, ack_marker)
                .map_err(yomi_storage::map_err)
        })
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
