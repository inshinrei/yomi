use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::cell::Cell;

use hashbrown::HashTable;

use crate::alias::{self, AliasMap, AliasRing};
use crate::hash::hash_one;
pub use crate::outcome::BindOutcome;
use crate::remote::{RemoteId, RemoteRaw};
use crate::{CodecCap, EncodeWait, EntityKey, EntityKind, LocalId};

pub const PAIR_CAP: usize = 16_384;
pub const ALIAS_CAP: usize = 1_024;

struct Loc {
    hash: u64,
    index: u32,
}

struct Slot {
    kind: u16,
    local: u64,
    remote: RemoteRaw,
    queue: u8,
    visited: Cell<bool>,
    live: bool,
}

enum Step {
    Freed,
    Requeued,
    Empty,
}

pub struct IdMap {
    slots: Vec<Slot>,
    free: Vec<u32>,
    by_local: HashTable<Loc>,
    by_remote: HashTable<Loc>,
    small: VecDeque<u32>,
    main: VecDeque<u32>,
    ghost: VecDeque<u64>,
    pub(crate) alias: AliasMap,
    pub(crate) ring: AliasRing,
    next_local: u64,
    live: usize,
    small_live: usize,
    main_live: usize,
    evictions: u64,
    pair_cap: usize,
    small_cap: usize,
    ghost_cap: usize,
}

impl Default for IdMap {
    fn default() -> Self {
        Self::new()
    }
}

impl IdMap {
    pub fn new() -> Self {
        Self::make(PAIR_CAP, PAIR_CAP / 10, PAIR_CAP)
    }

    #[cfg(test)]
    pub(crate) fn with_pair_cap(pairs: usize) -> Self {
        Self::make(pairs, (pairs / 10).max(1), pairs)
    }

    fn make(pair_cap: usize, small_cap: usize, ghost_cap: usize) -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            by_local: HashTable::new(),
            by_remote: HashTable::new(),
            small: VecDeque::new(),
            main: VecDeque::new(),
            ghost: VecDeque::new(),
            alias: AliasMap::with_hasher(crate::hash::IdBuildHasher),
            ring: AliasRing::new(),
            next_local: 1,
            live: 0,
            small_live: 0,
            main_live: 0,
            evictions: 0,
            pair_cap,
            small_cap: small_cap.max(1),
            ghost_cap,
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

    pub fn mint_local<T>(&mut self, kind: EntityKind) -> LocalId<T> {
        let _ = kind;
        LocalId::from_raw(self.mint_raw())
    }

    pub fn resolve_or_mint<T>(
        &mut self,
        _cap: &CodecCap,
        kind: EntityKind,
        remote: RemoteId<T>,
    ) -> BindOutcome<T> {
        let kind = kind.0;
        if let Some(index) = self.find_remote(kind, remote.raw()) {
            self.mark(index);
            let local = self.canonical_raw(kind, self.slots[index as usize].local);
            return BindOutcome::Existing(LocalId::from_raw(local));
        }
        let local = self.mint_raw();
        self.insert_pair(kind, local, remote.raw().clone());
        BindOutcome::Minted(LocalId::from_raw(local))
    }

    /// `prefer_visible` receives `(optimistic, current_holder)`.
    /// A return value that is neither id keeps `current_holder`.
    pub fn bind_or_collapse<T>(
        &mut self,
        _cap: &CodecCap,
        kind: EntityKind,
        optimistic: LocalId<T>,
        remote: RemoteId<T>,
        prefer_visible: impl Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
    ) -> BindOutcome<T> {
        let kind = kind.0;
        let optimistic_raw = optimistic.raw();
        if let Some(index) = self.find_remote(kind, remote.raw()) {
            let holder_raw = self.slots[index as usize].local;
            if holder_raw == optimistic_raw {
                self.mark(index);
                return BindOutcome::Existing(optimistic);
            }
            let holder = LocalId::from_raw(holder_raw);
            let choice = prefer_visible(optimistic, holder);
            let winner = if choice == optimistic || choice == holder {
                choice
            } else {
                holder
            };
            let dropped = if winner == optimistic {
                holder
            } else {
                optimistic
            };
            self.finish_collapse(kind, winner, dropped, remote);
            return BindOutcome::Collapsed { winner, dropped };
        }
        self.rebind(kind, optimistic_raw, remote.raw().clone());
        BindOutcome::Existing(optimistic)
    }

    pub fn require_remote<T>(
        &self,
        _cap: &CodecCap,
        kind: EntityKind,
        local: LocalId<T>,
    ) -> Result<RemoteId<T>, EncodeWait> {
        let kind_raw = kind.0;
        let canonical = self.canonical_raw(kind_raw, local.raw());
        if let Some(index) = self.find_local(kind_raw, canonical) {
            self.mark(index);
            return Ok(RemoteId::from_raw(
                self.slots[index as usize].remote.clone(),
            ));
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
        self.find_local(kind, canonical)
            .map(|index| &self.slots[index as usize].remote)
    }

    pub(crate) fn local_for(&self, kind: u16, remote: &RemoteRaw) -> Option<u64> {
        self.find_remote(kind, remote).map(|index| {
            let local = self.slots[index as usize].local;
            self.canonical_raw(kind, local)
        })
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

    fn mint_raw(&mut self) -> u64 {
        let issued = self.next_local;
        self.next_local = self.next_local.checked_add(1).unwrap_or(issued);
        issued
    }

    fn mark(&self, index: u32) {
        self.slots[index as usize].visited.set(true);
    }

    fn rebind(&mut self, kind: u16, local: u64, remote: RemoteRaw) {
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
        remote: RemoteId<T>,
    ) {
        let winner_raw = winner.raw();
        let dropped_raw = dropped.raw();
        let remote_raw = remote.raw().clone();
        if let Some(index) = self.find_local(kind, winner_raw)
            && self.slots[index as usize].remote != remote_raw
        {
            self.detach(index);
        }
        if let Some(index) = self.find_local(kind, dropped_raw) {
            self.detach(index);
        }
        if let Some(index) = self.find_remote(kind, &remote_raw) {
            self.mark(index);
        } else {
            self.insert_pair(kind, winner_raw, remote_raw);
        }
        alias::remember(self, kind, dropped_raw, winner_raw);
    }

    fn insert_pair(&mut self, kind: u16, local: u64, remote: RemoteRaw) {
        let remote_hash = remote_hash(kind, &remote);
        let to_main = self.take_ghost(remote_hash);
        let queue = if to_main { 1 } else { 0 };
        let index = self.alloc_slot(kind, local, remote, queue);
        let local_hash = local_hash(kind, local);
        self.by_local.insert_unique(
            local_hash,
            Loc {
                hash: local_hash,
                index,
            },
            |loc| loc.hash,
        );
        self.by_remote.insert_unique(
            remote_hash,
            Loc {
                hash: remote_hash,
                index,
            },
            |loc| loc.hash,
        );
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
        slot.visited.set(false);
        slot.live = true;
        index
    }

    fn make_room(&mut self) {
        let bound = self.pair_cap.saturating_mul(2).saturating_add(2);
        let mut steps = 0usize;
        while self.live > self.pair_cap {
            let force = steps >= bound;
            match self.evict_one(force) {
                Step::Empty => break,
                Step::Freed | Step::Requeued => {}
            }
            steps = steps.saturating_add(1);
            if steps > bound.saturating_add(self.pair_cap) {
                break;
            }
        }
    }

    fn evict_one(&mut self, force: bool) -> Step {
        let from_small = self.small_live > self.small_cap || self.main_live == 0;
        let from_small = if from_small && self.small_live > 0 {
            true
        } else if self.main_live > 0 {
            false
        } else {
            return Step::Empty;
        };
        let Some(index) = self.pop_live(from_small) else {
            return Step::Empty;
        };
        if self.slots[index as usize].visited.get() && !force {
            self.slots[index as usize].visited.set(false);
            self.slots[index as usize].queue = 1;
            if from_small {
                self.small_live -= 1;
                self.main_live += 1;
            }
            self.main.push_back(index);
            return Step::Requeued;
        }
        let hash = {
            let slot = &self.slots[index as usize];
            remote_hash(slot.kind, &slot.remote)
        };
        self.free_popped(index);
        self.push_ghost(hash);
        self.evictions = self.evictions.saturating_add(1);
        Step::Freed
    }

    fn pop_live(&mut self, small: bool) -> Option<u32> {
        loop {
            let index = if small {
                self.small.pop_front()
            } else {
                self.main.pop_front()
            }?;
            if self.slots[index as usize].live {
                return Some(index);
            }
        }
    }

    fn free_popped(&mut self, index: u32) {
        let queue = self.slots[index as usize].queue;
        let kind = self.slots[index as usize].kind;
        let local = self.slots[index as usize].local;
        let remote_hash = remote_hash(kind, &self.slots[index as usize].remote);
        let local_hash = local_hash(kind, local);
        erase_at(&mut self.by_local, local_hash, index);
        erase_at(&mut self.by_remote, remote_hash, index);
        self.slots[index as usize].live = false;
        self.live -= 1;
        if queue == 0 {
            self.small_live -= 1;
        } else {
            self.main_live -= 1;
        }
        self.free.push(index);
    }

    fn detach(&mut self, index: u32) {
        if !self.slots[index as usize].live {
            return;
        }
        let queue = self.slots[index as usize].queue;
        self.free_popped(index);
        if queue == 0 {
            remove_index(&mut self.small, index);
        } else {
            remove_index(&mut self.main, index);
        }
    }

    fn push_ghost(&mut self, hash: u64) {
        if self.ghost_cap == 0 {
            return;
        }
        while self.ghost.len() >= self.ghost_cap {
            self.ghost.pop_front();
        }
        self.ghost.push_back(hash);
    }

    fn take_ghost(&mut self, hash: u64) -> bool {
        let Some(pos) = self.ghost.iter().position(|item| *item == hash) else {
            return false;
        };
        self.ghost.remove(pos);
        true
    }

    fn find_local(&self, kind: u16, local: u64) -> Option<u32> {
        let hash = local_hash(kind, local);
        self.by_local
            .find(hash, |loc| {
                loc.hash == hash && self.local_matches(loc.index, kind, local)
            })
            .map(|loc| loc.index)
    }

    fn find_remote(&self, kind: u16, remote: &RemoteRaw) -> Option<u32> {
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
            visited: Cell::new(false),
            live: false,
        }
    }
}

fn local_hash(kind: u16, local: u64) -> u64 {
    hash_one(&(kind, local))
}

fn remote_hash(kind: u16, remote: &RemoteRaw) -> u64 {
    hash_one(&(kind, remote))
}

fn erase_at(table: &mut HashTable<Loc>, hash: u64, index: u32) {
    if let Ok(entry) = table.find_entry(hash, |loc| loc.hash == hash && loc.index == index) {
        let _ = entry.remove();
    }
}

fn remove_index(queue: &mut VecDeque<u32>, index: u32) {
    if let Some(pos) = queue.iter().position(|item| *item == index) {
        queue.remove(pos);
    }
}
