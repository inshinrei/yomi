use crate::edge::IdEdge;
use crate::persist::{EdgeTx, IdDecode, PersistError};
use crate::{BindOutcome, CodecCap, EntityKind, LocalId, RemoteId};

const JOURNAL_CAP: usize = 4_096;

enum Change {
    Bound {
        kind: u16,
        local: u64,
    },
    Collapse {
        kind: u16,
        dropped: u64,
        winner: u64,
    },
}

pub(crate) struct DiskView<'a, 't> {
    edge: &'a mut IdEdge,
    tx: &'t mut dyn EdgeTx,
    journal: alloc::vec::Vec<Change>,
    error: Option<PersistError>,
}

impl<'a, 't> DiskView<'a, 't> {
    pub(crate) fn new(edge: &'a mut IdEdge, tx: &'t mut dyn EdgeTx) -> Self {
        Self {
            edge,
            tx,
            journal: alloc::vec::Vec::new(),
            error: None,
        }
    }

    pub(crate) fn take_error(&mut self) -> Option<PersistError> {
        self.error.take()
    }

    pub(crate) fn persist(mut self) -> Result<usize, PersistError> {
        let journal = core::mem::take(&mut self.journal);
        let mut woke = 0usize;
        for change in journal {
            woke = woke.saturating_add(match change {
                Change::Bound { kind, local } => {
                    self.edge.persist_bound(self.tx, EntityKind(kind), local)?
                }
                Change::Collapse {
                    kind,
                    dropped,
                    winner,
                } => crate::edge_bind::persist_collapse(self.edge, self.tx, kind, dropped, winner)?,
            });
        }
        Ok(woke)
    }

    fn fail<T>(&mut self, err: PersistError) -> Result<T, PersistError> {
        if self.error.is_none() {
            self.error = Some(err);
        }
        Err(err)
    }

    fn note(&mut self, change: Change) -> Result<(), PersistError> {
        if self.journal.len() >= JOURNAL_CAP {
            return self.fail(PersistError::Constraint);
        }
        self.journal.push(change);
        Ok(())
    }

    fn canonical_remote<T: Copy>(
        &mut self,
        remote: RemoteId<T>,
    ) -> Result<RemoteId<T>, PersistError> {
        let Some((parent_kind, parent_local, id)) = self.edge.cap.scoped(&remote) else {
            return Ok(remote);
        };
        let parent =
            crate::edge_bind::canonical_parent(self.edge, self.tx, parent_kind.0, parent_local)?;
        Ok(self.edge.cap.remote_scoped(parent_kind, parent, id))
    }
}

impl IdDecode for DiskView<'_, '_> {
    fn resolve_or_mint<T: Copy>(
        &mut self,
        cap: &CodecCap,
        kind: EntityKind,
        remote: RemoteId<T>,
    ) -> Result<BindOutcome<T>, PersistError> {
        let remote = match self.canonical_remote(remote) {
            Ok(remote) => remote,
            Err(err) => return self.fail(err),
        };
        if let Err(err) = self.edge.hydrate_holder(self.tx, kind, &remote) {
            return self.fail(err);
        }
        let outcome = self.edge.ids.resolve_or_mint(cap, kind, remote);
        if let BindOutcome::Minted(local) = outcome
            && let Err(err) = self.note(Change::Bound {
                kind: kind.0,
                local: local.raw(),
            })
        {
            return Err(err);
        }
        Ok(outcome)
    }

    fn bind_or_collapse<T, F>(
        &mut self,
        cap: &CodecCap,
        kind: EntityKind,
        optimistic: LocalId<T>,
        remote: RemoteId<T>,
        prefer_visible: F,
    ) -> Result<BindOutcome<T>, PersistError>
    where
        T: Copy,
        F: Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    {
        let remote = match self.canonical_remote(remote) {
            Ok(remote) => remote,
            Err(err) => return self.fail(err),
        };
        if let Err(err) = self.edge.hydrate_local(self.tx, kind, optimistic.raw()) {
            return self.fail(err);
        }
        if let Err(err) = self.edge.hydrate_holder(self.tx, kind, &remote) {
            return self.fail(err);
        }
        let outcome = self
            .edge
            .ids
            .bind_or_collapse(cap, kind, optimistic, remote, prefer_visible);
        let noted = match outcome {
            BindOutcome::Existing(local) | BindOutcome::Minted(local) => self.note(Change::Bound {
                kind: kind.0,
                local: local.raw(),
            }),
            BindOutcome::Collapsed { winner, dropped } => self.note(Change::Collapse {
                kind: kind.0,
                dropped: dropped.raw(),
                winner: winner.raw(),
            }),
        };
        noted?;
        Ok(outcome)
    }
}
