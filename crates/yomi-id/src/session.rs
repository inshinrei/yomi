use crate::edge::IdEdge;
use crate::persist::{EdgeTx, PersistError};
use crate::{BindOutcome, CodecBoundary, EncodeLease, EntityKind, LocalId};

/// Scoped codec-edge handle. Bind, decode, encode, and abort run only here.
pub struct EdgeSession<'a> {
    edge: &'a mut IdEdge,
    tx: &'a mut dyn EdgeTx,
}

impl<'a> EdgeSession<'a> {
    pub fn attach(edge: &'a mut IdEdge, tx: &'a mut dyn EdgeTx) -> Self {
        Self { edge, tx }
    }

    pub fn restore(&mut self) -> Result<(), PersistError> {
        self.edge.restore(self.tx)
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

    pub fn abort(&mut self, high_water: u64) {
        self.edge.abort(high_water);
    }
}
