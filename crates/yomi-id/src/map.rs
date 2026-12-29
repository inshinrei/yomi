use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use hashbrown::HashTable;

use crate::alias::{self, AliasMap, AliasRing};
use crate::evict::{scoped_key, text_len};
use crate::hash::hash_one;
pub use crate::outcome::BindOutcome;
use crate::remote::{BorrowedRemote, RemoteId, RemoteRaw};
use crate::{CodecCap, EncodeWait, EntityKey, EntityKind, LocalId};

pub const PAIR_CAP: usize = 16_384;
pub const ALIAS_CAP: usize = 1_024;
pub const COLD_CAP: usize = 1_024;
pub const TEXT_BYTE_CAP: usize = 1024 * 1024;

pub(crate) struct Loc {
    pub(crate) hash: u64,
    pub(crate) index: u32,
}

pub(crate) struct Slot {
    pub(crate) kind: u16,
    pub(crate) local: u64,
    pub(crate) remote: RemoteRaw,
    pub(crate) queue: u8,
    pub(crate) visited: AtomicBool,
    pub(crate) live: bool,
}

pub(crate) struct Cold {
    pub(crate) kind: u16,
    pub(crate) local: u64,
    pub(crate) remote: RemoteRaw,
}

pub struct IdMap {
    pub(crate) slots: Vec<Slot>,
    pub(crate) free: Vec<u32>,
    pub(crate) by_local: HashTable<Loc>,
    pub(crate) by_remote: HashTable<Loc>,
    pub(crate) small: VecDeque<u32>,
    pub(crate) main: VecDeque<u32>,
    pub(crate) ghost: VecDeque<u64>,
    pub(crate) cold: VecDeque<Cold>,
    pub(crate) alias: AliasMap,
    pub(crate) ring: AliasRing,
    pub(crate) next_local: u64,
    pub(crate) live: usize,
    pub(crate) small_live: usize,
    pub(crate) main_live: usize,
    pub(crate) evictions: u64,
    pub(crate) text_bytes: usize,
    pub(crate) pair_cap: usize,
    pub(crate) small_cap: usize,
    pub(crate) ghost_cap: usize,
    pub(crate) cold_cap: usize,
}

impl Default for IdMap {
    fn default() -> Self {
        Self::new()
    }
}

impl IdMap {
    pub fn new() -> Self {
        Self::make(PAIR_CAP, PAIR_CAP / 10, PAIR_CAP, COLD_CAP)
    }

    #[cfg(test)]
    pub(crate) fn with_pair_cap(pairs: usize) -> Self {
        Self::with_caps(pairs, COLD_CAP)
    }

    #[cfg(test)]
    pub(crate) fn with_caps(pairs: usize, cold: usize) -> Self {
        Self::make(pairs, (pairs / 10).max(1), pairs, cold.max(1))
    }

    fn make(pair_cap: usize, small_cap: usize, ghost_cap: usize, cold_cap: usize) -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            by_local: HashTable::new(),
            by_remote: HashTable::new(),
            small: VecDeque::new(),
            main: VecDeque::new(),
            ghost: VecDeque::new(),
            cold: VecDeque::new(),
            alias: AliasMap::with_hasher(crate::hash::IdBuildHasher),
            ring: AliasRing::new(),
            next_local: 1,
            live: 0,
            small_live: 0,
            main_live: 0,
            evictions: 0,
            text_bytes: 0,
            pair_cap,
            small_cap: small_cap.max(1),
            ghost_cap,
            cold_cap,
        }
    }

    pub fn len(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    pub fn evictions(&self) -> u64 {
        self.evictions
    }

    pub fn text_bytes(&self) -> usize {
        self.text_bytes
    }

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        let _ = kind;
        LocalId::from_raw(self.mint_raw())
    }

    pub fn next_local(&self) -> u64 {
        self.next_local
    }

    pub(crate) fn each_bound(&self, mut visit: impl FnMut(u16, u64, &crate::remote::RemoteRaw)) {
        for slot in &self.slots {
            if slot.live {
                visit(slot.kind, slot.local, &slot.remote);
            }
        }
        for cold in &self.cold {
            visit(cold.kind, cold.local, &cold.remote);
        }
    }

    pub(crate) fn each_alias(&self, mut visit: impl FnMut(u16, u64, u64)) {
        for alias in &self.ring {
            visit(alias.kind, alias.dropped, alias.winner);
        }
    }

    /// Raise the issued high-water so persisted locals are not reissued.
    pub fn restore_high_water(&mut self, _cap: &CodecCap, high: u64) {
        if high >= self.next_local {
            self.next_local = high.saturating_add(1);
        }
    }

    pub fn resolve_or_mint<T>(
        &mut self,
        _cap: &CodecCap,
        kind: EntityKind,
        remote: RemoteId<T>,
    ) -> BindOutcome<T> {
        let kind = kind.0;
        if let Some(index) = self.lookup_remote(kind, remote.raw()) {
            self.mark(index);
            let local = self.canonical_raw(kind, self.slots[index as usize].local);
            return BindOutcome::Existing(LocalId::from_raw(local));
        }
        if let Some(local) = self.promote_cold(kind, remote.raw()) {
            let local = self.canonical_raw(kind, local);
            return BindOutcome::Existing(LocalId::from_raw(local));
        }
        let local = self.mint_raw();
        self.insert_pair(kind, local, self.store_remote(remote.raw().clone()));
        BindOutcome::Minted(LocalId::from_raw(local))
    }

    /// `prefer_visible` receives `(optimistic, current_holder)` after alias canonicalization.
    /// A return value that is neither id keeps `current_holder`.
    /// A local that was never minted stays unbound.
    /// A new remote on a bound local replaces the previous remote.
    /// After the alias ring drops a collapse, that dropped id resolves as itself.
    /// A pair that has left the cold ring is a miss, and the next resolve mints a new local.
    pub fn bind_or_collapse<T>(
        &mut self,
        _cap: &CodecCap,
        kind: EntityKind,
        optimistic: LocalId<T>,
        remote: RemoteId<T>,
        prefer_visible: impl Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    ) -> BindOutcome<T> {
        let kind = kind.0;
        let optimistic_raw = self.canonical_raw(kind, optimistic.raw());
        if !self.issued(optimistic_raw) {
            return BindOutcome::Existing(LocalId::from_raw(optimistic_raw));
        }
        let owned = self.store_remote(remote.raw().clone());
        let holder_slot = self
            .lookup_remote(kind, &owned)
            .map(|index| self.canonical_raw(kind, self.slots[index as usize].local));
        let holder_raw = if let Some(holder_raw) = holder_slot {
            holder_raw
        } else if let Some(local) = self.promote_cold(kind, &owned) {
            self.canonical_raw(kind, local)
        } else {
            self.rebind(kind, optimistic_raw, owned);
            return BindOutcome::Existing(LocalId::from_raw(optimistic_raw));
        };
        if holder_raw == optimistic_raw {
            if let Some(index) = self.lookup_remote(kind, &owned) {
                self.mark(index);
            }
            return BindOutcome::Existing(LocalId::from_raw(holder_raw));
        }
        let optimistic_id = LocalId::from_raw(optimistic_raw);
        let holder = LocalId::from_raw(holder_raw);
        let choice = prefer_visible(optimistic_id, holder);
        let winner = if choice == optimistic_id || choice == holder {
            choice
        } else {
            holder
        };
        let dropped = if winner == optimistic_id {
            holder
        } else {
            optimistic_id
        };
        self.finish_collapse(kind, winner, dropped, &owned);
        BindOutcome::Collapsed { winner, dropped }
    }

    pub fn require_remote<'a, T>(
        &'a self,
        _cap: &CodecCap,
        kind: EntityKind,
        local: LocalId<T>,
    ) -> Result<BorrowedRemote<'a, T>, EncodeWait> {
        let kind_raw = kind.0;
        let canonical = self.canonical_raw(kind_raw, local.raw());
        if let Some(index) = self.find_local(kind_raw, canonical) {
            self.mark(index);
            return Ok(BorrowedRemote::from_raw(&self.slots[index as usize].remote));
        }
        if let Some(remote) = self.cold_remote(kind_raw, canonical) {
            return Ok(BorrowedRemote::from_raw(remote));
        }
        Err(EncodeWait::PendingRemote(EntityKey {
            kind,
            local_raw: canonical,
        }))
    }

    pub fn canonical<T>(&self, kind: EntityKind, id: LocalId<T>) -> LocalId<T> {
        LocalId::from_raw(self.canonical_raw(kind.0, id.raw()))
    }

    pub(crate) fn remote_at(&self, kind: u16, local: u64) -> Option<&RemoteRaw> {
        let canonical = self.canonical_raw(kind, local);
        if let Some(index) = self.find_local(kind, canonical) {
            return Some(&self.slots[index as usize].remote);
        }
        self.cold_remote(kind, canonical)
    }

    pub(crate) fn local_for(&self, kind: u16, remote: &RemoteRaw) -> Option<u64> {
        if let Some(index) = self.lookup_remote(kind, remote) {
            let local = self.slots[index as usize].local;
            return Some(self.canonical_raw(kind, local));
        }
        self.cold_local(kind, remote)
            .map(|local| self.canonical_raw(kind, local))
    }

    pub(crate) fn next_raw(&self) -> u64 {
        self.next_local
    }

    pub(crate) fn canonical_raw(&self, kind: u16, mut local: u64) -> u64 {
        let start = local;
        let mut guard = 0usize;
        while guard < ALIAS_CAP {
            let Some(next) = self.alias.get(&(kind, local)).copied() else {
                return local;
            };
            if next == local || next == start {
                return local;
            }
            local = next;
            guard += 1;
        }
        local
    }

    pub(crate) fn issued(&self, raw: u64) -> bool {
        raw > 0 && raw < self.next_local
    }

    fn mint_raw(&mut self) -> u64 {
        let issued = self.next_local;
        self.next_local = self.next_local.checked_add(1).unwrap_or(issued);
        issued
    }

    fn mark(&self, index: u32) {
        self.slots[index as usize]
            .visited
            .store(true, Ordering::Relaxed);
    }

    pub(crate) fn drop_pair(&mut self, kind: u16, local: u64) {
        if let Some(index) = self.find_local(kind, local) {
            self.detach(index);
        }
    }

    pub(crate) fn rebind(&mut self, kind: u16, local: u64, remote: RemoteRaw) {
        self.forget_cold(kind, local, &remote);
        if let Some(index) = self.find_local(kind, local) {
            self.detach(index);
        }
        self.insert_pair(kind, local, remote);
    }

    fn finish_collapse<T>(
        &mut self,
        kind: u16,
        winner: LocalId<T>,
        dropped: LocalId<T>,
        remote: &RemoteRaw,
    ) {
        let winner_raw = winner.raw();
        let dropped_raw = dropped.raw();
        self.forget_cold(kind, winner_raw, remote);
        self.forget_cold(kind, dropped_raw, remote);
        if let Some(index) = self.find_local(kind, winner_raw)
            && &self.slots[index as usize].remote != remote
        {
            self.detach(index);
        }
        if let Some(index) = self.find_local(kind, dropped_raw) {
            self.detach(index);
        }
        if let Some(index) = self.lookup_remote(kind, remote) {
            self.mark(index);
        } else {
            self.insert_pair(kind, winner_raw, remote.clone());
        }
        alias::remember(self, kind, dropped_raw, winner_raw);
        self.retarget_scoped(kind, dropped_raw, winner_raw);
    }

    pub(crate) fn insert_pair(&mut self, kind: u16, local: u64, remote: RemoteRaw) {
        let remote = self.store_remote(remote);
        let admitted = remote_hash(kind, &remote);
        let to_main = self.take_ghost(admitted);
        let queue = if to_main { 1 } else { 0 };
        let index = self.alloc_slot(kind, local, remote, queue);
        let local_hash = local_hash(kind, local);
        let stored_hash = remote_hash(kind, &self.slots[index as usize].remote);
        self.by_local.insert_unique(
            local_hash,
            Loc {
                hash: local_hash,
                index,
            },
            |loc| loc.hash,
        );
        self.by_remote.insert_unique(
            stored_hash,
            Loc {
                hash: stored_hash,
                index,
            },
            |loc| loc.hash,
        );
        self.text_bytes += text_len(&self.slots[index as usize].remote);
        if to_main {
            self.main.push_back(index);
            self.main_live += 1;
        } else {
            self.small.push_back(index);
            self.small_live += 1;
        }
        self.live += 1;
        self.make_room();
    }

    fn alloc_slot(&mut self, kind: u16, local: u64, remote: RemoteRaw, queue: u8) -> u32 {
        let index = if let Some(index) = self.free.pop() {
            index
        } else {
            let index = u32::try_from(self.slots.len()).unwrap_or(u32::MAX);
            self.slots.push(Slot::empty());
            index
        };
        let slot = &mut self.slots[index as usize];
        slot.kind = kind;
        slot.local = local;
        slot.remote = remote;
        slot.queue = queue;
        slot.visited.store(false, Ordering::Relaxed);
        slot.live = true;
        index
    }

    fn store_remote(&self, remote: RemoteRaw) -> RemoteRaw {
        match remote {
            RemoteRaw::ScopedInt64 {
                parent_kind,
                parent_local,
                id,
            } => RemoteRaw::ScopedInt64 {
                parent_kind,
                parent_local: self.canonical_raw(parent_kind, parent_local),
                id,
            },
            other => other,
        }
    }

    fn lookup_remote(&self, kind: u16, remote: &RemoteRaw) -> Option<u32> {
        let scoped = scoped_key(self, remote);
        let remote = scoped.as_ref().unwrap_or(remote);
        self.find_remote(kind, remote)
    }

    pub(crate) fn find_local(&self, kind: u16, local: u64) -> Option<u32> {
        let hash = local_hash(kind, local);
        self.by_local
            .find(hash, |loc| {
                loc.hash == hash && self.local_matches(loc.index, kind, local)
            })
            .map(|loc| loc.index)
    }

    pub(crate) fn find_remote(&self, kind: u16, remote: &RemoteRaw) -> Option<u32> {
        let hash = remote_hash(kind, remote);
        self.by_remote
            .find(hash, |loc| {
                loc.hash == hash && self.remote_matches(loc.index, kind, remote)
            })
            .map(|loc| loc.index)
    }

    fn local_matches(&self, index: u32, kind: u16, local: u64) -> bool {
        let slot = &self.slots[index as usize];
        slot.live && slot.kind == kind && slot.local == local
    }

    fn remote_matches(&self, index: u32, kind: u16, remote: &RemoteRaw) -> bool {
        let slot = &self.slots[index as usize];
        slot.live && slot.kind == kind && &slot.remote == remote
    }
}

impl Slot {
    fn empty() -> Self {
        Self {
            kind: 0,
            local: 0,
            remote: RemoteRaw::Int64(0),
            queue: 0,
            visited: AtomicBool::new(false),
            live: false,
        }
    }
}

pub(crate) fn local_hash(kind: u16, local: u64) -> u64 {
    hash_one(&(kind, local))
}

pub(crate) fn remote_hash(kind: u16, remote: &RemoteRaw) -> u64 {
    hash_one(&(kind, remote))
}

#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    assert!(core::mem::size_of::<IdMap>() == 384);
    assert!(core::mem::align_of::<IdMap>() == 8);
};

#[cfg(target_arch = "wasm32")]
const _: () = {
    assert!(core::mem::size_of::<IdMap>() == 200);
    assert!(core::mem::align_of::<IdMap>() == 8);
};

pub(crate) fn erase_at(table: &mut HashTable<Loc>, hash: u64, index: u32) {
    if let Ok(entry) = table.find_entry(hash, |loc| loc.hash == hash && loc.index == index) {
        let _ = entry.remove();
    }
}
