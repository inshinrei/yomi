use crate::edge::IdEdge;
use crate::persist::{EdgeTx, IdDecode, PersistError};
use crate::{BindOutcome, CodecCap, EntityKind, LocalId, RemoteId};

const JOURNAL_CAP: usize = 4_096;

pub(crate) struct DiskView<'a, 't> {
    edge: &'a mut IdEdge,
    tx: &'t mut dyn EdgeTx,
    changes: usize,
    error: Option<PersistError>,
}

impl<'a, 't> DiskView<'a, 't> {
    pub(crate) fn new(edge: &'a mut IdEdge, tx: &'t mut dyn EdgeTx) -> Self {
        Self {
            edge,
            tx,
            changes: 0,
            error: None,
        }
    }

    pub(crate) fn take_error(&mut self) -> Option<PersistError> {
        self.error.take()
    }

    fn fail<T>(&mut self, err: PersistError) -> Result<T, PersistError> {
        if self.error.is_none() {
            self.error = Some(err);
        }
        Err(err)
    }

    fn note(&mut self) -> Result<(), PersistError> {
        if self.changes >= JOURNAL_CAP {
            return self.fail(PersistError::Constraint);
        }
        self.changes += 1;
        Ok(())
    }
}

impl IdDecode for DiskView<'_, '_> {
    fn resolve_or_mint<T: Copy>(
        &mut self,
        cap: &CodecCap,
        kind: EntityKind,
        remote: RemoteId<T>,
    ) -> Result<BindOutcome<T>, PersistError> {
        let remote = match crate::edge_bind::canonical_remote(self.edge, self.tx, remote) {
            Ok(remote) => remote,
            Err(err) => return self.fail(err),
        };
        if let Err(err) = crate::edge_bind::hydrate_holder(self.edge, self.tx, kind, &remote) {
            return self.fail(err);
        }
        let outcome = self.edge.ids.resolve_or_mint(cap, kind, remote);
        if let BindOutcome::Minted(local) = outcome {
            if let Err(err) = self.note() {
                return Err(err);
            }
            match crate::edge_bind::persist_bound(self.edge, self.tx, kind, local.raw()) {
                Ok(woke) => {
                    self.edge.handed = self.edge.handed.max(self.edge.ids.next_local());
                    self.edge.woke = self.edge.woke.saturating_add(woke);
                }
                Err(err) => return self.fail(err),
            }
        }
        Ok(outcome)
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
        if let Err(err) = self.note() {
            return Err(err);
        }
        match self
            .edge
            .bind_in_tx(self.tx, kind, optimistic, remote, prefer_visible)
        {
            Ok(outcome) => Ok(outcome),
            Err(err) => self.fail(err),
        }
    }
}
