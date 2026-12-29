use crate::edge::IdEdge;
use crate::persist::{EdgeTx, PersistError};
use crate::{BindOutcome, CodecBoundary, EncodeLease, EntityKind, LocalId};

/// Scoped codec-edge handle. Constructed only by [`drive_edge`].
pub struct EdgeSession<'a, T: EdgeTx> {
    edge: &'a mut IdEdge,
    tx: &'a mut T,
    error: Option<PersistError>,
}

impl<T: EdgeTx> EdgeSession<'_, T> {
    pub fn tx(&mut self) -> &mut T {
        self.tx
    }

    pub fn mint_local<U>(&mut self, kind: EntityKind) -> LocalId<U> {
        self.edge.mint_local(kind)
    }

    pub fn bind_ack<C, U, F>(
        &mut self,
        kind: EntityKind,
        optimistic: LocalId<U>,
        ack: &[u8],
        prefer_visible: F,
    ) -> Result<BindOutcome<U>, PersistError>
    where
        C: CodecBoundary,
        U: Copy,
        F: Fn(LocalId<U>, LocalId<U>) -> LocalId<U>,
    {
        self.refuse()?;
        let result =
            self.edge
                .bind_ack_in_tx::<C, U, F>(self.tx, kind, optimistic, ack, prefer_visible);
        self.latch(result)
    }

    pub fn decode<C: CodecBoundary>(
        &mut self,
        raw: &[u8],
    ) -> Result<C::DomainPayload, PersistError> {
        self.refuse()?;
        let result = self.edge.decode_in_tx::<C>(self.tx, raw);
        self.latch(result)
    }

    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
        target: LocalId<()>,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        self.guarded(|session| {
            if !session.tx.lease_held(seq_id, lease_gen)? {
                return Ok(EncodeLease::Stale);
            }
            session
                .edge
                .encode_claimed::<C>(session.tx, seq_id, lease_gen, payload, target)
        })
    }

    pub fn encode_held<C: CodecBoundary>(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
        target: LocalId<()>,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        self.edge
            .encode_claimed::<C>(self.tx, seq_id, lease_gen, payload, target)
    }

    pub fn guarded<R>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<R, PersistError>,
    ) -> Result<R, PersistError> {
        self.refuse()?;
        let result = body(self);
        self.latch(result)
    }

    fn refuse(&self) -> Result<(), PersistError> {
        match self.error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn latch<R>(&mut self, result: Result<R, PersistError>) -> Result<R, PersistError> {
        if let Err(err) = result
            && self.error.is_none()
        {
            self.error = Some(err);
        }
        result
    }
}

/// Restore once and run the driver body.
#[doc(hidden)]
pub fn drive_edge<T, R>(
    edge: &mut IdEdge,
    tx: &mut T,
    body: impl FnOnce(&mut EdgeSession<'_, T>) -> Result<R, PersistError>,
) -> Result<R, PersistError>
where
    T: EdgeTx,
{
    edge.restore(tx)?;
    let mut session = EdgeSession {
        edge,
        tx,
        error: None,
    };
    let result = body(&mut session);
    match session.error {
        Some(err) => Err(err),
        None => result,
    }
}

/// Roll memory back after a failed driver transaction.
#[doc(hidden)]
pub fn abort_edge(edge: &mut IdEdge) {
    edge.abort();
}
