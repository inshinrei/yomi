use crate::edge::IdEdge;
use crate::persist::{EdgeTx, PersistError};
use crate::{BindOutcome, CodecBoundary, EncodeLease, EntityKind, LocalId};

/// Scoped codec-edge handle. Constructed only by [`drive_edge`].
pub struct EdgeSession<'a> {
    edge: &'a mut IdEdge,
    tx: &'a mut dyn EdgeTx,
}

impl<'a> EdgeSession<'a> {
    fn attach(edge: &'a mut IdEdge, tx: &'a mut dyn EdgeTx) -> Self {
        Self { edge, tx }
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        self.edge.mint_local(kind)
    }

    pub fn bind_ack<C, T, F>(
        &mut self,
        kind: EntityKind,
        optimistic: LocalId<T>,
        ack: &[u8],
        prefer_visible: F,
    ) -> Result<BindOutcome<T>, PersistError>
    where
        C: CodecBoundary,
        T: Copy,
        F: Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    {
        self.edge
            .bind_ack_in_tx::<C, T, F>(self.tx, kind, optimistic, ack, prefer_visible)
    }

    pub fn decode<C: CodecBoundary>(
        &mut self,
        raw: &[u8],
    ) -> Result<C::DomainPayload, PersistError> {
        self.edge.decode_in_tx::<C>(self.tx, raw)
    }

    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        self.edge
            .encode_claimed::<C>(self.tx, seq_id, lease_gen, payload)
    }
}

/// Restore, run codec-edge work, and abort memory if the body fails.
pub fn drive_edge<R>(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    body: impl FnOnce(&mut EdgeSession<'_>) -> Result<R, PersistError>,
) -> Result<R, PersistError> {
    let mut session = EdgeSession::attach(edge, tx);
    session.edge.restore(session.tx)?;
    let result = body(&mut session);
    if result.is_err() {
        let high = session
            .tx
            .high_water()
            .unwrap_or_else(|_| session.edge.next_local().saturating_sub(1));
        session.edge.abort(high);
    }
    result
}

/// Roll memory back from a persisted high-water reader.
pub fn rollback_edge(edge: &mut IdEdge, persist: &mut dyn crate::HighWater) {
    let high = persist
        .read_high_water()
        .unwrap_or_else(|_| edge.next_local().saturating_sub(1));
    edge.abort(high);
}
