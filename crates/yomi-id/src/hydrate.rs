use crate::alias;
use crate::{CodecCap, EntityKind, IdMap, LocalId, RemoteId};

impl IdMap {
    /// Admit a persisted local so `issued` holds after restart.
    pub fn admit_issued(&mut self, cap: &CodecCap, local: u64) -> bool {
        if local == 0 {
            return false;
        }
        self.restore_high_water(cap, local);
        self.issued(local)
    }

    /// Load a persisted pair for an issued local. Unissued locals stay unbound.
    pub fn hydrate_remote<T>(
        &mut self,
        _cap: &CodecCap,
        kind: EntityKind,
        local: LocalId<T>,
        remote: RemoteId<T>,
    ) -> bool {
        if !self.issued(local.raw()) {
            return false;
        }
        let canonical = self.canonical_raw(kind.0, local.raw());
        if canonical != local.raw() {
            return self
                .remote_at(kind.0, canonical)
                .is_some_and(|have| have == remote.raw());
        }
        if let Some(have) = self.remote_at(kind.0, local.raw()) {
            return have == remote.raw();
        }
        if self.local_for(kind.0, remote.raw()).is_some() {
            return false;
        }
        self.rebind(kind.0, local.raw(), remote.raw().clone());
        true
    }

    /// Restore a persisted collapse alias. Both locals must already be issued.
    pub fn hydrate_alias(
        &mut self,
        _cap: &CodecCap,
        kind: EntityKind,
        dropped: u64,
        winner: u64,
    ) -> bool {
        if dropped == 0 || winner == 0 || dropped == winner {
            return false;
        }
        if !self.issued(dropped) || !self.issued(winner) {
            return false;
        }
        alias::remember(self, kind.0, dropped, winner);
        true
    }

    pub fn bound_remote<'a, T>(
        &'a self,
        cap: &CodecCap,
        kind: EntityKind,
        local: LocalId<T>,
    ) -> Option<crate::BorrowedRemote<'a, T>> {
        self.require_remote(cap, kind, local).ok()
    }

    pub fn is_issued(&self, _cap: &CodecCap, local: u64) -> bool {
        self.issued(local)
    }

    /// True when this map already holds a remote for `local` or its alias winner.
    /// Does not return the remote, so callers need no `CodecCap`.
    pub fn has_bound(&self, kind: crate::EntityKind, local: u64) -> bool {
        self.remote_at(kind.0, local).is_some()
    }

    pub(crate) fn forget_pair(&mut self, kind: u16, local: u64) {
        if let Some(index) = self.find_local(kind, local) {
            self.detach(index);
        }
        self.forget_cold_local(kind, local);
    }
}

impl crate::IdDecode for IdMap {
    fn resolve_or_mint<T: Copy>(
        &mut self,
        cap: &CodecCap,
        kind: EntityKind,
        remote: RemoteId<T>,
    ) -> Result<crate::BindOutcome<T>, crate::PersistError> {
        Ok(IdMap::resolve_or_mint(self, cap, kind, remote))
    }

    fn bind_or_collapse<T, F>(
        &mut self,
        cap: &CodecCap,
        kind: EntityKind,
        optimistic: LocalId<T>,
        remote: RemoteId<T>,
        prefer_visible: F,
    ) -> Result<crate::BindOutcome<T>, crate::PersistError>
    where
        T: Copy,
        F: Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    {
        Ok(IdMap::bind_or_collapse(
            self,
            cap,
            kind,
            optimistic,
            remote,
            prefer_visible,
        ))
    }
}
