use crate::edge::IdEdge;
use crate::persist::{EdgeTx, PersistError};
use crate::{BindOutcome, CodecBoundary, EncodeLease, EntityKind, LocalId};

/// Scoped codec-edge handle. Constructed only by [`drive_edge`].
pub struct EdgeSession<'a> {
    edge: &'a mut IdEdge,
}

impl EdgeSession<'_> {
    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        self.edge.mint_local(kind)
    }

    pub fn bind_ack<C, T, F>(
        &mut self,
        tx: &mut dyn EdgeTx,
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
            .bind_ack_in_tx::<C, T, F>(tx, kind, optimistic, ack, prefer_visible)
    }

    pub fn decode<C: CodecBoundary>(
        &mut self,
        tx: &mut dyn EdgeTx,
        raw: &[u8],
    ) -> Result<C::DomainPayload, PersistError> {
        self.edge.decode_in_tx::<C>(tx, raw)
    }

    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        tx: &mut dyn EdgeTx,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        self.edge
            .encode_claimed::<C>(tx, seq_id, lease_gen, payload)
    }
}

/// Restore once and run the driver body, or roll memory back when `tx` is absent.
#[doc(hidden)]
pub fn drive_edge<T, R>(
    edge: &mut IdEdge,
    tx: Option<&mut T>,
    body: Option<impl FnOnce(&mut EdgeSession<'_>, &mut T) -> Result<R, PersistError>>,
) -> Result<Option<R>, PersistError>
where
    T: EdgeTx,
{
    let (Some(tx), Some(body)) = (tx, body) else {
        edge.abort(edge.next_local().saturating_sub(1));
        return Ok(None);
    };
    edge.restore(tx)?;
    let mut session = EdgeSession { edge };
    body(&mut session, tx).map(Some)
}
