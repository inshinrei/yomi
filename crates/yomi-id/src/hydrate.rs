use crate::alias;
use crate::parts::parts_of;
use crate::{CodecCap, EntityKind, IdMap, LocalId, RemoteId, RemoteParts};

impl IdMap {
    /// Admit a persisted local so `issued` holds after restart.
    pub fn admit_issued(&mut self, _cap: &CodecCap, local: u64) -> bool {
        if local == 0 {
            return false;
        }
        if local >= self.next_local {
            self.next_local = local.saturating_add(1);
        }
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

    /// Restore a persisted collapse alias. Both locals must be admissible.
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

    pub fn remote_parts(
        &self,
        _cap: &CodecCap,
        kind: EntityKind,
        local: u64,
    ) -> Option<RemoteParts> {
        self.remote_at(kind.0, local).map(parts_of)
    }

    pub fn is_issued(&self, _cap: &CodecCap, local: u64) -> bool {
        self.issued(local)
    }
}
