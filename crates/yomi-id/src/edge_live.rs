use crate::edge::IdEdge;
use crate::persist::{EdgeTx, IdDecode, PersistError};
use crate::{BindOutcome, CodecCap, EntityKind, LocalId, RemoteId};

pub(crate) struct DiskView<'a, 't> {
    edge: &'a mut IdEdge,
    tx: &'t mut dyn EdgeTx,
    error: Option<PersistError>,
}

impl<'a, 't> DiskView<'a, 't> {
    pub(crate) fn new(edge: &'a mut IdEdge, tx: &'t mut dyn EdgeTx) -> Self {
        Self {
            edge,
            tx,
            error: None,
        }
    }

    pub(crate) fn take_error(&mut self) -> Option<PersistError> {
        self.error.take()
    }

    fn capture<T>(&mut self, result: Result<T, PersistError>) -> Result<T, PersistError> {
        match result {
            Ok(value) => Ok(value),
            Err(err) => {
                if self.error.is_none() {
                    self.error = Some(err);
                }
                Err(err)
            }
        }
    }

    fn refuse(&self) -> Result<(), PersistError> {
        match self.error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn resolve_inner<T: Copy>(
        &mut self,
        cap: &CodecCap,
        kind: EntityKind,
        remote: RemoteId<T>,
    ) -> Result<BindOutcome<T>, PersistError> {
        let remote = memory_remote(self.edge, remote);
        if self.edge.ids.local_for(kind.0, remote.raw()).is_some() {
            return Ok(self.edge.ids.resolve_or_mint(cap, kind, remote));
        }
        let remote = crate::edge_bind::canonical_remote(self.edge, self.tx, remote)?;
        crate::edge_bind::hydrate_holder(self.edge, self.tx, kind, &remote)?;
        let outcome = self.edge.ids.resolve_or_mint(cap, kind, remote);
        if let BindOutcome::Minted(local) = outcome {
            let woke = crate::edge_bind::persist_bound(self.edge, self.tx, kind, local.raw())?;
            self.edge.handed = self.edge.handed.max(self.edge.ids.next_local());
            self.edge.woke = self.edge.woke.saturating_add(woke);
        }
        Ok(outcome)
    }

    fn bind_inner<T, F>(
        &mut self,
        kind: EntityKind,
        optimistic: LocalId<T>,
        remote: RemoteId<T>,
        prefer_visible: F,
    ) -> Result<BindOutcome<T>, PersistError>
    where
        T: Copy,
        F: Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    {
        self.edge
            .bind_in_tx(self.tx, kind, optimistic, remote, prefer_visible)
    }
}

impl IdDecode for DiskView<'_, '_> {
    fn resolve_or_mint<T: Copy>(
        &mut self,
        cap: &CodecCap,
        kind: EntityKind,
        remote: RemoteId<T>,
    ) -> Result<BindOutcome<T>, PersistError> {
        self.refuse()?;
        let result = self.resolve_inner(cap, kind, remote);
        self.capture(result)
    }

    fn bind_or_collapse<T, F>(
        &mut self,
        _cap: &CodecCap,
        kind: EntityKind,
        optimistic: LocalId<T>,
        remote: RemoteId<T>,
        prefer_visible: F,
    ) -> Result<BindOutcome<T>, PersistError>
    where
        T: Copy,
        F: Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    {
        self.refuse()?;
        let result = self.bind_inner(kind, optimistic, remote, prefer_visible);
        self.capture(result)
    }
}

fn memory_remote<T: Copy>(edge: &IdEdge, remote: RemoteId<T>) -> RemoteId<T> {
    let Some((parent_kind, parent_local, id)) = edge.cap.scoped(&remote) else {
        return remote;
    };
    let parent = edge
        .ids
        .canonical(parent_kind, LocalId::<()>::from_raw(parent_local))
        .raw();
    edge.cap.remote_scoped(parent_kind, parent, id)
}
