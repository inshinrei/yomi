use crate::persist::{EdgeTx, IdPersist, ParkWrite, PersistError, RemoteCols};
use crate::{
    BindOutcome, CodecBoundary, CodecCap, EncodeWait, EntityKey, EntityKind, IdMap, LocalId,
    RemoteId,
};

/// Cap and map owned at the codec edge. Hosts never name `CodecCap`.
pub struct IdEdge {
    cap: CodecCap,
    ids: IdMap,
}

/// One bind request. `prefer_visible` chooses the surviving local on collapse.
pub struct BindAsk<T, F> {
    pub kind: EntityKind,
    pub optimistic: LocalId<T>,
    pub remote: RemoteId<T>,
    pub prefer_visible: F,
}

/// Memory undo for a bind that has not committed.
pub struct BindTicket {
    high: u64,
}

impl BindTicket {
    pub fn empty() -> Self {
        Self { high: 0 }
    }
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
    pub fn new() -> Self {
        Self {
            cap: CodecCap::new(),
            ids: IdMap::new(),
        }
    }

    pub fn ids(&self) -> &IdMap {
        &self.ids
    }

    pub fn ids_mut(&mut self) -> &mut IdMap {
        &mut self.ids
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        self.ids.mint_local(kind)
    }

    pub fn remote_i64<T>(&self, id: i64) -> RemoteId<T> {
        self.cap.remote_i64(id)
    }

    pub fn remote_scoped<T>(
        &self,
        parent_kind: EntityKind,
        parent_local: u64,
        id: i64,
    ) -> RemoteId<T> {
        self.cap.remote_scoped(parent_kind, parent_local, id)
    }

    /// Retx issued locals from the persisted high-water mark.
    pub fn restore(&mut self, tx: &mut dyn IdPersist) -> Result<(), PersistError> {
        let high = tx.high_water()?;
        self.ids.restore_high_water(&self.cap, high);
        Ok(())
    }

    /// Bind on the live map inside the caller's transaction.
    /// Call [`Self::commit`] after the transaction commits, or [`Self::rollback`] if it fails.
    pub fn bind_in_tx<T, F>(
        &mut self,
        tx: &mut dyn EdgeTx,
        ask: BindAsk<T, F>,
    ) -> Result<(BindOutcome<T>, BindTicket), PersistError>
    where
        T: Copy,
        F: Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    {
        self.restore(tx)?;
        if !self.ids.is_issued(&self.cap, ask.optimistic.raw()) {
            return Err(PersistError::Constraint);
        }
        self.hydrate_local(tx, ask.kind, ask.optimistic.raw())?;
        self.hydrate_holder(tx, ask.kind, &ask.remote)?;
        let ticket = BindTicket {
            high: self.ids.next_local(),
        };
        let outcome = self.ids.bind_or_collapse(
            &self.cap,
            ask.kind,
            ask.optimistic,
            ask.remote.clone(),
            ask.prefer_visible,
        );
        self.persist_outcome(tx, ask.kind, outcome)?;
        Ok((outcome, ticket))
    }

    /// Inbound resolve on the live map, including mutations already made by decode.
    pub fn resolve_in_tx<T: Copy>(
        &mut self,
        tx: &mut dyn EdgeTx,
        kind: EntityKind,
        remote: RemoteId<T>,
    ) -> Result<(BindOutcome<T>, BindTicket), PersistError> {
        self.restore(tx)?;
        self.hydrate_holder(tx, kind, &remote)?;
        let ticket = BindTicket {
            high: self.ids.next_local(),
        };
        let outcome = self.ids.resolve_or_mint(&self.cap, kind, remote);
        self.persist_outcome(tx, kind, outcome)?;
        Ok((outcome, ticket))
    }

    pub fn commit(&mut self, ticket: BindTicket) {
        let _ = ticket.high;
    }

    pub fn rollback_ticket(&mut self, ticket: BindTicket) {
        let _ = ticket.high;
    }

    pub fn rollback_after_crash(&mut self) {
        self.ids = IdMap::new();
    }

    /// Drop locals minted by a bind whose transaction rolled back, then reload.
    pub fn rollback(
        &mut self,
        tx: &mut dyn IdPersist,
        ticket: BindTicket,
    ) -> Result<(), PersistError> {
        let _ = ticket;
        self.ids = IdMap::new();
        self.restore(tx)
    }

    /// Encode a claimed payload. Hydrate each dep at most once, then park or requeue.
    pub fn encode_claimed<C: CodecBoundary>(
        &mut self,
        tx: &mut dyn EdgeTx,
        seq_id: u64,
        lease_gen: u64,
        payload: &C::DomainPayload,
    ) -> Result<EncodeLease<C::WireBytes>, PersistError> {
        self.restore(tx)?;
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

    fn persist_outcome<T: Copy>(
        &mut self,
        tx: &mut dyn EdgeTx,
        kind: EntityKind,
        outcome: BindOutcome<T>,
    ) -> Result<(), PersistError> {
        match outcome {
            BindOutcome::Existing(local) | BindOutcome::Minted(local) => {
                self.persist_bound(tx, kind, local.raw())
            }
            BindOutcome::Collapsed { winner, dropped } => {
                let _ = tx.delete_id(kind.0, dropped.raw())?;
                tx.insert_alias(kind.0, dropped.raw(), winner.raw())?;
                tx.retarget_alias(kind.0, dropped.raw(), winner.raw())?;
                tx.rewrite_outbox_local(kind.0, dropped.raw(), winner.raw())?;
                self.retarget_children(tx, kind.0, dropped.raw(), winner.raw())?;
                self.persist_bound(tx, kind, winner.raw())?;
                tx.wake(EntityKey {
                    kind,
                    local_raw: dropped.raw(),
                })?;
                tx.evict_alias()?;
                Ok(())
            }
        }
    }

    fn persist_bound(
        &mut self,
        tx: &mut dyn EdgeTx,
        kind: EntityKind,
        local: u64,
    ) -> Result<(), PersistError> {
        if !self.ids.is_issued(&self.cap, local) {
            return Err(PersistError::Constraint);
        }
        let Some(remote) = self
            .ids
            .bound_remote(&self.cap, kind, LocalId::<()>::from_raw(local))
        else {
            return Ok(());
        };
        let cols = cols_from_borrowed(&self.cap, remote)?;
        if let Some(holder) = tx.id_by_remote(kind.0, &cols)?
            && holder != local
        {
            return Err(PersistError::Constraint);
        }
        if tx.id_by_local(kind.0, local)?.as_ref() != Some(&cols) {
            if tx.id_by_local(kind.0, local)?.is_some() {
                let _ = tx.delete_id(kind.0, local)?;
            }
            tx.insert_id(kind.0, local, &cols)?;
        }
        tx.note_local(local)?;
        if cols.shape == 3 {
            tx.note_local(cols.parent_local)?;
        }
        tx.wake(EntityKey {
            kind,
            local_raw: local,
        })?;
        Ok(())
    }

    fn hydrate_holder<T>(
        &mut self,
        tx: &mut dyn IdPersist,
        kind: EntityKind,
        remote: &RemoteId<T>,
    ) -> Result<(), PersistError> {
        let mut cols = cols_from_remote(&self.cap, remote)?;
        if cols.shape == 3 {
            cols.parent_local = canonical_local(tx, cols.parent_kind, cols.parent_local)?;
        }
        if let Some(holder) = tx.id_by_remote(kind.0, &cols)? {
            self.hydrate_local(tx, kind, holder)?;
        }
        Ok(())
    }

    fn hydrate_local(
        &mut self,
        tx: &mut dyn IdPersist,
        kind: EntityKind,
        local: u64,
    ) -> Result<bool, PersistError> {
        let mut current = local;
        if let Some(winner) = tx.alias_winner(kind.0, current)? {
            if tx.alias_winner(kind.0, winner)?.is_some() {
                return Err(PersistError::Constraint);
            }
            admit(&mut self.ids, &self.cap, current)?;
            admit(&mut self.ids, &self.cap, winner)?;
            if !self.ids.hydrate_alias(&self.cap, kind, current, winner) {
                return Err(PersistError::Constraint);
            }
            current = winner;
        }
        let Some(cols) = tx.id_by_local(kind.0, current)? else {
            return Ok(false);
        };
        admit(&mut self.ids, &self.cap, current)?;
        let remote = remote_from_cols::<()>(&self.cap, &cols)?;
        if !self
            .ids
            .hydrate_remote(&self.cap, kind, LocalId::from_raw(current), remote)
        {
            return Err(PersistError::Constraint);
        }
        Ok(true)
    }

    fn retarget_children(
        &mut self,
        tx: &mut dyn EdgeTx,
        parent_kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), PersistError> {
        let children = tx.scoped_children(parent_kind, dropped)?;
        for (kind, local, id) in children {
            let next = RemoteCols {
                shape: 3,
                parent_kind,
                parent_local: winner,
                remote_int: id,
                remote_text: alloc::string::String::new(),
            };
            if let Some(holder) = tx.id_by_remote(kind, &next)?
                && holder != local
            {
                let _ = tx.delete_id(kind, local)?;
                tx.insert_alias(kind, local, holder)?;
                tx.retarget_alias(kind, local, holder)?;
                tx.rewrite_outbox_local(kind, local, holder)?;
                tx.wake(EntityKey {
                    kind: EntityKind(kind),
                    local_raw: local,
                })?;
                tx.wake(EntityKey {
                    kind: EntityKind(kind),
                    local_raw: holder,
                })?;
                continue;
            }
            let _ = tx.delete_id(kind, local)?;
            tx.insert_id(kind, local, &next)?;
        }
        Ok(())
    }
}

impl Default for IdEdge {
    fn default() -> Self {
        Self::new()
    }
}

fn admit(ids: &mut IdMap, cap: &CodecCap, local: u64) -> Result<(), PersistError> {
    if ids.admit_issued(cap, local) {
        Ok(())
    } else {
        Err(PersistError::Constraint)
    }
}

fn canonical_local(tx: &mut dyn IdPersist, kind: u16, local: u64) -> Result<u64, PersistError> {
    let Some(winner) = tx.alias_winner(kind, local)? else {
        return Ok(local);
    };
    if tx.alias_winner(kind, winner)?.is_some() {
        return Err(PersistError::Constraint);
    }
    Ok(winner)
}

fn cols_from_remote<T>(cap: &CodecCap, remote: &RemoteId<T>) -> Result<RemoteCols, PersistError> {
    cols_from_parts(cap.i64(remote), cap.text(remote), cap.scoped(remote))
}

fn cols_from_borrowed<T>(
    cap: &CodecCap,
    remote: crate::BorrowedRemote<'_, T>,
) -> Result<RemoteCols, PersistError> {
    cols_from_parts(cap.i64(&remote), cap.text(&remote), cap.scoped(&remote))
}

fn cols_from_parts(
    int: Option<i64>,
    text: Option<&str>,
    scoped: Option<(EntityKind, u64, i64)>,
) -> Result<RemoteCols, PersistError> {
    if let Some(id) = int {
        return Ok(RemoteCols {
            shape: 1,
            parent_kind: 0,
            parent_local: 0,
            remote_int: id,
            remote_text: alloc::string::String::new(),
        });
    }
    if let Some(text) = text {
        return Ok(RemoteCols {
            shape: 2,
            parent_kind: 0,
            parent_local: 0,
            remote_int: 0,
            remote_text: text.into(),
        });
    }
    if let Some((parent_kind, parent_local, id)) = scoped {
        return Ok(RemoteCols {
            shape: 3,
            parent_kind: parent_kind.0,
            parent_local,
            remote_int: id,
            remote_text: alloc::string::String::new(),
        });
    }
    Err(PersistError::Corrupt)
}

fn remote_from_cols<T>(cap: &CodecCap, cols: &RemoteCols) -> Result<RemoteId<T>, PersistError> {
    match cols.shape {
        1 => Ok(cap.remote_i64(cols.remote_int)),
        2 => cap
            .remote_text(cols.remote_text.as_str())
            .map_err(|_| PersistError::Corrupt),
        3 => Ok(cap.remote_scoped(
            EntityKind(cols.parent_kind),
            cols.parent_local,
            cols.remote_int,
        )),
        _ => Err(PersistError::Corrupt),
    }
}

const _: () = {
    assert!(core::mem::size_of::<BindTicket>() == 8);
    assert!(core::mem::align_of::<BindTicket>() == 8);
};

#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    assert!(core::mem::size_of::<IdEdge>() == 384);
    assert!(core::mem::align_of::<IdEdge>() == 8);
};

#[cfg(target_arch = "wasm32")]
const _: () = {
    assert!(core::mem::size_of::<IdEdge>() == 200);
    assert!(core::mem::align_of::<IdEdge>() == 8);
};
