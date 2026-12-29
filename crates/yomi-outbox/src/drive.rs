use yomi_id::{
    BindOutcome, CodecBoundary, EdgeSession, EncodeLease, EntityKind, IdEdge, IdPersist, LocalId,
    PersistError, RemoteCols, drive_edge,
};
use yomi_storage::{StorageError, StoragePort, StorageTx};

use crate::{OutboxWaits, OutboxWorker};

/// Codec-edge work plus domain writes in one `write_tx`.
pub struct EdgeBody<'s, 'w, 'e, 't> {
    session: &'s mut EdgeSession<'e>,
    waits: &'w mut OutboxWaits<'t>,
}

impl EdgeBody<'_, '_, '_, '_> {
    pub fn tx(&mut self) -> &mut dyn StorageTx {
        self.waits.tx_mut()
    }

    pub fn worker(&mut self) -> &mut OutboxWorker {
        self.waits.worker_mut()
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        self.session.mint_local(kind)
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
        self.session
            .bind_ack::<C, (), _>(self.waits, kind, optimistic, ack, prefer_visible)
    }

    pub fn decode<C: CodecBoundary>(
        &mut self,
        raw: &[u8],
    ) -> Result<C::DomainPayload, PersistError> {
        self.session.decode::<C>(self.waits, raw)
    }

    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        self.session
            .encode_claimed::<C>(self.waits, seq_id, lease_gen, payload)
    }
}

struct Mark(u64);

impl IdPersist for Mark {
    fn high_water(&mut self) -> Result<u64, PersistError> {
        Ok(self.0)
    }
    fn id_by_local(&mut self, _kind: u16, _local: u64) -> Result<Option<RemoteCols>, PersistError> {
        Ok(None)
    }
    fn id_by_remote(
        &mut self,
        _kind: u16,
        _remote: &RemoteCols,
    ) -> Result<Option<u64>, PersistError> {
        Ok(None)
    }
    fn insert_id(
        &mut self,
        _kind: u16,
        _local: u64,
        _remote: &RemoteCols,
    ) -> Result<(), PersistError> {
        Err(PersistError::Constraint)
    }
    fn delete_id(&mut self, _kind: u16, _local: u64) -> Result<bool, PersistError> {
        Ok(false)
    }
    fn alias_winner(&mut self, _kind: u16, _dropped: u64) -> Result<Option<u64>, PersistError> {
        Ok(None)
    }
    fn insert_alias(
        &mut self,
        _kind: u16,
        _dropped: u64,
        _winner: u64,
    ) -> Result<(), PersistError> {
        Err(PersistError::Constraint)
    }
    fn retarget_alias(&mut self, _kind: u16, _from: u64, _to: u64) -> Result<(), PersistError> {
        Ok(())
    }
    fn note_local(&mut self, _local: u64) -> Result<(), PersistError> {
        Ok(())
    }
    fn scoped_children(
        &mut self,
        _parent_kind: u16,
        _parent_local: u64,
    ) -> Result<alloc::vec::Vec<(u16, u64, i64)>, PersistError> {
        Ok(alloc::vec::Vec::new())
    }
    fn rewrite_outbox_local(
        &mut self,
        _kind: u16,
        _dropped: u64,
        _winner: u64,
    ) -> Result<(), PersistError> {
        Ok(())
    }
    fn evict_alias(&mut self) -> Result<(), PersistError> {
        Ok(())
    }
}

/// Open an edge from the store's persisted high-water mark.
pub fn open_edge<S: StoragePort>(store: &S) -> Result<IdEdge, StorageError> {
    let high = store.read_tx(|rx| rx.id_high_water())?;
    IdEdge::open(&mut Mark(high)).map_err(yomi_storage::persist_err)
}

/// Open an edge from a transaction's persisted high-water mark.
pub fn open_edge_tx(tx: &mut dyn StorageTx) -> Result<IdEdge, StorageError> {
    let high = tx.id_high_water()?;
    IdEdge::open(&mut Mark(high)).map_err(yomi_storage::persist_err)
}

/// Run codec-edge work in `write_tx`. On failure, memory and worker state
/// roll back once, and `next_local` stays at or above every local already handed out.
pub fn edge_commit<S, R>(
    store: &mut S,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    now_ms: u64,
    body: impl FnOnce(&mut EdgeBody<'_, '_, '_, '_>) -> Result<R, PersistError>,
) -> Result<R, StorageError>
where
    S: StoragePort,
{
    let flight = worker.in_flight_seq();
    let pruned = worker.count(yomi_prim::Counter::DeadLetterPruned);
    let result = store.write_tx(|tx| {
        let mut waits = OutboxWaits::new(worker, tx, now_ms);
        let run = |session: &mut EdgeSession<'_>, waits: &mut OutboxWaits<'_>| {
            let mut body_cx = EdgeBody { session, waits };
            body(&mut body_cx)
        };
        drive_edge(edge, Some(&mut waits), Some(run))
            .map_err(yomi_storage::persist_err)?
            .ok_or(StorageError::Constraint)
    });
    if result.is_err() {
        let _ = drive_edge(
            edge,
            None::<&mut OutboxWaits<'_>>,
            None::<fn(&mut EdgeSession<'_>, &mut OutboxWaits<'_>) -> Result<(), PersistError>>,
        );
        worker.restore_tx_state(flight, pruned);
    }
    result
}
