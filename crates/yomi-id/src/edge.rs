use crate::persist::{EdgeTx, HighWater, IdPersist, ParkWrite, PersistError};
use crate::{BindOutcome, CodecBoundary, CodecCap, EncodeWait, EntityKind, IdMap, LocalId};

/// Cap and map owned at the codec edge. Hosts never name `CodecCap`.
pub struct IdEdge {
    pub(crate) cap: CodecCap,
    pub(crate) ids: IdMap,
    pub(crate) handed: u64,
    pub(crate) woke: usize,
}

/// Result of encoding a claimed lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodeLease<W> {
    Ready(W),
    Parked,
    Requeued,
    Stale,
}

impl IdEdge {
    /// Load the persisted high-water mark from a one-method reader.
    ///
    /// The mark is read through [`HighWater`], not supplied as a `u64`.
    /// `yomi-id` cannot seal `HighWater` across crates: this crate cannot
    /// name the storage types, so a foreign impl can still lie. Hosts open
    /// through the outbox driver, which reads the store.
    pub fn open(persist: &mut dyn HighWater) -> Result<Self, PersistError> {
        let high_water = persist.high_water()?;
        let cap = CodecCap::new();
        let mut ids = IdMap::new();
        ids.restore_high_water(&cap, high_water);
        Ok(Self {
            cap,
            ids,
            handed: high_water.saturating_add(1).max(1),
            woke: 0,
        })
    }

    pub fn take_woke(&mut self) -> usize {
        let woke = self.woke;
        self.woke = 0;
        woke
    }

    pub fn ids(&self) -> &IdMap {
        &self.ids
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        let id = self.ids.mint_local(kind);
        self.handed = self.handed.max(self.ids.next_local());
        id
    }

    pub fn next_local(&self) -> u64 {
        self.ids.next_local().max(self.handed)
    }

    /// Reload issued locals from the persisted high-water mark.
    pub(crate) fn restore(&mut self, tx: &mut dyn HighWater) -> Result<(), PersistError> {
        let high = tx.high_water()?;
        self.ids.restore_high_water(&self.cap, high);
        self.handed = self.handed.max(self.ids.next_local());
        Ok(())
    }

    /// Bind an ack on the live map inside the caller's transaction.
    pub(crate) fn bind_ack_in_tx<C, T, F>(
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
        let remote = C::remote_from_ack(&self.cap, ack).map_err(|_| PersistError::Corrupt)?;
        self.bind_in_tx(tx, kind, optimistic, remote, prefer_visible)
    }

    pub(crate) fn bind_in_tx<T, F>(
        &mut self,
        tx: &mut dyn EdgeTx,
        kind: EntityKind,
        optimistic: LocalId<T>,
        remote: crate::RemoteId<T>,
        prefer_visible: F,
    ) -> Result<BindOutcome<T>, PersistError>
    where
        T: Copy,
        F: Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    {
        if !self.ids.is_issued(&self.cap, optimistic.raw()) {
            return Err(PersistError::Constraint);
        }
        self.hydrate_local(tx, kind, optimistic.raw())?;
        self.hydrate_holder(tx, kind, &remote)?;
        let outcome =
            self.ids
                .bind_or_collapse(&self.cap, kind, optimistic, remote, prefer_visible);
        self.handed = self.handed.max(self.ids.next_local());
        self.woke = self
            .woke
            .saturating_add(self.persist_outcome(tx, kind, outcome)?);
        Ok(outcome)
    }

    /// Decode inbound bytes, persist every bind the codec made, and wake waiters.
    pub(crate) fn decode_in_tx<C: CodecBoundary>(
        &mut self,
        tx: &mut dyn EdgeTx,
        raw: &[u8],
    ) -> Result<C::DomainPayload, PersistError> {
        let mut before_pairs = alloc::vec::Vec::new();
        self.ids.each_bound(|kind, local, remote| {
            before_pairs.push((kind, local, remote.clone()));
        });
        let mut before_alias = alloc::vec::Vec::new();
        self.ids.each_alias(|kind, dropped, winner| {
            before_alias.push((kind, dropped, winner));
        });
        let payload =
            C::decode_inbound(&self.cap, &mut self.ids, raw).map_err(|_| PersistError::Corrupt)?;
        self.handed = self.handed.max(self.ids.next_local());
        crate::edge_live::persist_delta(self, tx, &before_pairs, &before_alias)?;
        Ok(payload)
    }

    /// Drop uncommitted map mutations. `next_local` never falls below a handed-out local.
    pub(crate) fn abort(&mut self) {
        let keep = self.ids.next_local().max(self.handed);
        self.ids = IdMap::new();
        self.ids
            .restore_high_water(&self.cap, keep.saturating_sub(1));
        self.handed = keep;
        self.woke = 0;
    }

    /// Encode a claimed payload. Hydrate each dep at most once, then park or requeue.
    pub(crate) fn encode_claimed<C: CodecBoundary>(
        &mut self,
        tx: &mut dyn EdgeTx,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        let mut seen = alloc::vec::Vec::new();
        loop {
            match C::encode_outbound(&self.cap, &self.ids, payload) {
                Ok(wire) => {
                    if !tx.lease_held(seq_id, lease_gen)? {
                        return Ok(EncodeLease::Stale);
                    }
                    return Ok(EncodeLease::Ready(wire));
                }
                Err(EncodeWait::PendingRemote(dep)) => {
                    if seen.contains(&dep) {
                        return Err(PersistError::Constraint);
                    }
                    seen.push(dep);
                    let hydrated = self.hydrate_local(tx, dep.kind, dep.local_raw)?;
                    if hydrated
                        && self
                            .ids
                            .require_remote(
                                &self.cap,
                                dep.kind,
                                LocalId::<()>::from_raw(dep.local_raw),
                            )
                            .is_ok()
                    {
                        continue;
                    }
                    if hydrated {
                        return Err(PersistError::Constraint);
                    }
                    return match tx.park(seq_id, lease_gen, dep)? {
                        ParkWrite::Stale => Ok(EncodeLease::Stale),
                        ParkWrite::Applied => {
                            if tx.row_pending(seq_id)? {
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

    pub(crate) fn persist_outcome<T: Copy>(
        &mut self,
        tx: &mut dyn EdgeTx,
        kind: EntityKind,
        outcome: BindOutcome<T>,
    ) -> Result<usize, PersistError> {
        crate::edge_bind::persist_outcome(self, tx, kind, outcome)
    }

    pub(crate) fn persist_bound(
        &mut self,
        tx: &mut dyn EdgeTx,
        kind: EntityKind,
        local: u64,
    ) -> Result<usize, PersistError> {
        crate::edge_bind::persist_bound(self, tx, kind, local)
    }

    pub(crate) fn hydrate_holder<T>(
        &mut self,
        tx: &mut dyn IdPersist,
        kind: EntityKind,
        remote: &crate::RemoteId<T>,
    ) -> Result<(), PersistError> {
        crate::edge_bind::hydrate_holder(self, tx, kind, remote)
    }

    pub(crate) fn hydrate_local(
        &mut self,
        tx: &mut dyn IdPersist,
        kind: EntityKind,
        local: u64,
    ) -> Result<bool, PersistError> {
        crate::edge_bind::hydrate_local(self, tx, kind, local)
    }
}

#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    assert!(core::mem::size_of::<IdEdge>() == 400);
    assert!(core::mem::align_of::<IdEdge>() == 8);
    assert!(core::mem::size_of::<EncodeLease<()>>() == 1);
    assert!(core::mem::align_of::<EncodeLease<()>>() == 1);
};

#[cfg(target_arch = "wasm32")]
const _: () = {
    assert!(core::mem::size_of::<IdEdge>() == 216);
    assert!(core::mem::align_of::<IdEdge>() == 8);
    assert!(core::mem::size_of::<EncodeLease<()>>() == 1);
    assert!(core::mem::align_of::<EncodeLease<()>>() == 1);
};
