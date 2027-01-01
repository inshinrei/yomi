use slotmap::{DefaultKey, SlotMap};
use yomi_core::{DbOp, ParentWrite, RankWrite};
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::DirtyBitset;
use yomi_storage::StorageError;

use crate::delta::Delta;
use crate::interest::{BitPool, InterestTable};
use crate::paint::{DrainScratch, LiveRow, MEMBERSHIP_CAP, Painted, diff_delta, load_live};
use crate::patch::{PENDING_WRITE_CAP, PatchArgs, PatchDrain, PendingWrite, patch_list};
use crate::rows::QueryRows;
use crate::spec::{
    IVM_FULL_REQUERY_DIRTY_PERCENT, MAX_QUERIES, QuerySpec, clamp_ivm_dirty_percent, op_key,
    op_parent_write,
};
use crate::{QueryError, QueryId};

const MAX_GENERATION: u32 = 0x00ff_ffff;

#[derive(Clone, Copy, Debug)]
pub(crate) struct QuerySlot {
    spec: QuerySpec,
    bit: u8,
    id: QueryId,
}

/// SlotMap registry of live list and keyed subscriptions.
pub struct QueryEngine {
    slots: SlotMap<DefaultKey, QuerySlot>,
    owners: [Option<DefaultKey>; MAX_QUERIES],
    bits: BitPool,
    dirty: DirtyBitset<4>,
    kinds: InterestTable<EntityKind>,
    parents: InterestTable<(EntityKind, EntityKey)>,
    parent_kinds: InterestTable<EntityKind>,
    keys: InterestTable<EntityKey>,
    generations: [u32; MAX_QUERIES],
    versions: [u64; MAX_QUERIES],
    painted: Vec<Painted>,
    scratch: DrainScratch,
    pending: Vec<(usize, QueryId, Vec<LiveRow>)>,
    writes: Vec<PendingWrite>,
    write_overflow: bool,
    requery_dirty_percent: u8,
    stamp_scratch: Vec<(u64, u64)>,
    patch_stamps: Vec<(usize, u64, u64)>,
}

impl Default for QueryEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl QueryEngine {
    pub fn new() -> Self {
        Self {
            slots: SlotMap::with_capacity(MAX_QUERIES),
            owners: [None; MAX_QUERIES],
            bits: BitPool::new(),
            dirty: DirtyBitset::default(),
            kinds: InterestTable::with_capacity(),
            parents: InterestTable::with_capacity(),
            parent_kinds: InterestTable::with_capacity(),
            keys: InterestTable::with_capacity(),
            generations: [0; MAX_QUERIES],
            versions: [0; MAX_QUERIES],
            painted: vec![Painted::default(); MAX_QUERIES],
            scratch: DrainScratch::default(),
            pending: Vec::with_capacity(MAX_QUERIES),
            writes: Vec::with_capacity(PENDING_WRITE_CAP),
            write_overflow: false,
            requery_dirty_percent: IVM_FULL_REQUERY_DIRTY_PERCENT,
            stamp_scratch: Vec::with_capacity(PENDING_WRITE_CAP),
            patch_stamps: Vec::with_capacity(PENDING_WRITE_CAP.saturating_mul(4)),
        }
    }

    /// Clamp the dirty-percent cutoff at the boundary. B5 set the default to
    /// 100, so drain keeps the dirty-only path.
    pub fn set_requery_dirty_percent(&mut self, percent: u8) {
        self.requery_dirty_percent = clamp_ivm_dirty_percent(percent);
    }

    pub fn requery_dirty_percent(&self) -> u8 {
        self.requery_dirty_percent
    }

    /// Every new subscription starts pending so the first drain reports it.
    ///
    /// A bit whose generation is exhausted is retired and never returned to the
    /// free stack. Each retirement shrinks capacity by one.
    pub fn subscribe(&mut self, spec: QuerySpec) -> Result<QueryId, QueryError> {
        loop {
            let Some(bit) = self.bits.take() else {
                return Err(QueryError::Full);
            };
            let index = usize::from(bit);
            let Some(generation) = self.generations[index].checked_add(1) else {
                continue;
            };
            if generation > MAX_GENERATION {
                continue;
            }
            self.generations[index] = generation;
            let id = QueryId::pack(bit, generation);
            let key = self.slots.insert(QuerySlot { spec, bit, id });
            self.owners[index] = Some(key);
            self.painted[index].clear();
            self.watch(spec, index);
            self.dirty.mark(index);
            return Ok(id);
        }
    }

    /// Unknown or stale ids are ignored. The query bit is cleared before reuse.
    pub fn unsubscribe(&mut self, id: QueryId) {
        let Some((index, key, slot)) = self.live_slot(id) else {
            return;
        };
        self.slots.remove(key);
        self.unwatch(slot.spec, index);
        self.dirty.clear(index);
        self.owners[index] = None;
        self.painted[index].clear();
        if self.generations[index] < MAX_GENERATION {
            self.bits.give(slot.bit);
        }
    }

    /// Map `EntityKey` writes onto matching queries.
    ///
    /// A key alone does not name a parent, so every parent-scoped list of that
    /// kind is marked. Kind-wide lists and keyed watches stay exact.
    pub fn mark_dirty(&mut self, keys: &[EntityKey]) {
        self.write_overflow = true;
        for key in keys {
            self.mark_write(*key, ParentWrite::Keep, None, false);
        }
    }

    /// Mark queries hit by core `DbOp`s through the dirty-bit indexes.
    ///
    /// Without a stored previous parent this over-approximates: every
    /// parent-scoped list of that kind is marked.
    pub fn note_ops(&mut self, ops: &[DbOp]) {
        for op in ops {
            self.mark_write(op_key(op), op_parent_write(op), None, false);
            self.record_write(PendingWrite {
                key: op_key(op),
                patch: matches!(
                    op,
                    DbOp::Put {
                        parent: ParentWrite::Keep,
                        rank: RankWrite::Keep,
                        ..
                    }
                ),
            });
        }
    }

    /// Note writes whose previous stored parent is already known.
    pub fn note_applied(&mut self, ops: &[crate::AppliedOp]) {
        for op in ops {
            self.mark_write(op.key, op.write, op.previous, true);
            self.record_write(PendingWrite {
                key: op.key,
                patch: op.patch(),
            });
        }
    }

    fn record_write(&mut self, write: PendingWrite) {
        if self.writes.len() == PENDING_WRITE_CAP {
            self.write_overflow = true;
            return;
        }
        self.writes.push(write);
    }

    fn patch_batch(&self) -> bool {
        !self.write_overflow
            && !self.writes.is_empty()
            && self.writes.iter().all(|write| write.patch)
    }

    /// Drain pending queries into `out`, which is cleared first.
    ///
    /// Hosts call this only after `apply_entity_ops` and `enqueue_in_tx` commit.
    /// Lists and keyed watches read membership, `rev`, and bytes from committed
    /// storage. The stamp is `entity.rev`. A write that is not committed is
    /// invisible to both.
    ///
    /// Builds every delta in scratch, then commits membership, versions, and
    /// dirty bits. A storage error empties `out` and leaves pending state and
    /// painted membership unchanged.
    ///
    /// Per-query live buffers stay in a pool capped at [`crate::MAX_QUERIES`].
    /// A drain never needs more buffers than dirty bits, so the pool cannot
    /// overflow. Slot and payload capacity are kept across drains.
    ///
    /// A steady-state NativeStore drain of unchanged keyed or list rows
    /// allocates at most 7 times on the bench counter, including 2 from
    /// `read_tx`. The rest come from rusqlite and SQLite prepared-statement
    /// reuse. That count stays constant for 1 or 8 rows and for 4-byte or
    /// 4096-byte payloads.
    pub fn drain_deltas<R: QueryRows + ?Sized>(
        &mut self,
        rows: &R,
        out: &mut Vec<Delta>,
    ) -> Result<(), StorageError> {
        out.clear();
        let patch = self.patch_batch();
        let mut used = 0;
        let mut patched = [false; MAX_QUERIES];
        self.patch_stamps.clear();
        for bit in self.dirty.iter_ones() {
            debug_assert!(self.owners[bit].is_some(), "dirty bit without a live owner");
            let Some(key) = self.owners[bit] else {
                continue;
            };
            debug_assert!(self.slots.contains_key(key), "owner missing from slots");
            let Some(slot) = self.slots.get(key) else {
                continue;
            };
            if patch {
                let version = self.versions[bit].saturating_add(1);
                match slot.spec {
                    QuerySpec::List { .. } => {
                        match patch_list(PatchArgs {
                            query_id: slot.id,
                            version,
                            spec: slot.spec,
                            painted: &self.painted[bit],
                            writes: &self.writes,
                            rows,
                            bytes: &mut self.scratch.payload,
                            stamps: &mut self.stamp_scratch,
                        }) {
                            Ok(PatchDrain::Scan) => {}
                            Ok(PatchDrain::Idle) => {
                                patched[bit] = true;
                                continue;
                            }
                            Ok(PatchDrain::Delta(delta)) => {
                                for (local, rev) in self.stamp_scratch.iter().copied() {
                                    if self.patch_stamps.len() == self.patch_stamps.capacity() {
                                        break;
                                    }
                                    self.patch_stamps.push((bit, local, rev));
                                }
                                patched[bit] = true;
                                out.push(delta);
                                continue;
                            }
                            Err(err) => {
                                out.clear();
                                return Err(err);
                            }
                        }
                    }
                    QuerySpec::Key { .. } => {}
                }
            }
            if used == self.pending.len() {
                debug_assert!(self.pending.len() < MAX_QUERIES);
                self.pending
                    .push((bit, slot.id, Vec::with_capacity(MEMBERSHIP_CAP)));
            }
            self.pending[used].0 = bit;
            self.pending[used].1 = slot.id;
            if let Err(err) = load_live(slot.spec, rows, &mut self.pending[used].2) {
                out.clear();
                return Err(err);
            }
            used += 1;
        }
        for index in 0..used {
            core::mem::swap(&mut self.scratch.live, &mut self.pending[index].2);
            let version = self.versions[self.pending[index].0].saturating_add(1);
            if let Some(delta) = diff_delta(
                self.pending[index].1,
                version,
                &self.painted[self.pending[index].0],
                &mut self.scratch,
            ) {
                out.push(delta);
            }
            core::mem::swap(&mut self.scratch.live, &mut self.pending[index].2);
        }
        for (bit, _, live) in self.pending.iter().take(used) {
            if out
                .iter()
                .any(|delta| delta.query_id.bit() as usize == *bit)
            {
                self.versions[*bit] = self.versions[*bit].saturating_add(1);
            }
            self.painted[*bit].commit(live);
        }
        for (bit, flag) in patched.iter().enumerate() {
            if *flag && out.iter().any(|delta| delta.query_id.bit() as usize == bit) {
                self.versions[bit] = self.versions[bit].saturating_add(1);
            }
        }
        for (bit, local, rev) in self.patch_stamps.iter().copied() {
            self.painted[bit].set_stamp(local, rev);
        }
        self.patch_stamps.clear();
        self.dirty.clear_all();
        self.writes.clear();
        self.write_overflow = false;
        Ok(())
    }

    fn live_slot(&self, id: QueryId) -> Option<(usize, DefaultKey, QuerySlot)> {
        let index = usize::from(id.bit());
        if index >= MAX_QUERIES {
            return None;
        }
        let key = self.owners[index]?;
        let slot = *self.slots.get(key)?;
        (slot.id == id).then_some((index, key, slot))
    }

    fn mark_write(
        &mut self,
        key: EntityKey,
        write: ParentWrite,
        previous: Option<EntityKey>,
        previous_known: bool,
    ) {
        if let Some(bits) = self.kinds.get(key.kind) {
            self.dirty.union_with(&bits);
        }
        if !previous_known {
            if let Some(bits) = self.parent_kinds.get(key.kind) {
                self.dirty.union_with(&bits);
            }
        } else {
            if let ParentWrite::Set(parent) = write
                && let Some(bits) = self.parents.get((key.kind, parent))
            {
                self.dirty.union_with(&bits);
            }
            if let Some(previous) = previous
                && write != ParentWrite::Set(previous)
                && let Some(bits) = self.parents.get((key.kind, previous))
            {
                self.dirty.union_with(&bits);
            }
        }
        if let Some(bits) = self.keys.get(key) {
            self.dirty.union_with(&bits);
        }
    }

    fn watch(&mut self, spec: QuerySpec, bit: usize) {
        match spec {
            QuerySpec::List {
                kind,
                parent: Some(parent),
            } => {
                self.parents.insert_bit((kind, parent), bit);
                self.parent_kinds.insert_bit(kind, bit);
            }
            QuerySpec::List { kind, parent: None } => self.kinds.insert_bit(kind, bit),
            QuerySpec::Key { key } => self.keys.insert_bit(key, bit),
        }
    }

    fn unwatch(&mut self, spec: QuerySpec, bit: usize) {
        match spec {
            QuerySpec::List {
                kind,
                parent: Some(parent),
            } => {
                self.parents.remove_bit((kind, parent), bit);
                self.parent_kinds.remove_bit(kind, bit);
            }
            QuerySpec::List { kind, parent: None } => self.kinds.remove_bit(kind, bit),
            QuerySpec::Key { key } => self.keys.remove_bit(key, bit),
        }
    }

    #[cfg(test)]
    pub(crate) fn indexes_are_empty(&self) -> bool {
        self.kinds.is_empty()
            && self.parents.is_empty()
            && self.parent_kinds.is_empty()
            && self.keys.is_empty()
            && self.bits.is_full()
            && self.dirty.iter_ones().next().is_none()
            && self.owners.iter().all(Option::is_none)
            && self.painted.iter().all(|painted| painted.ids.is_empty())
    }

    #[cfg(test)]
    pub(crate) fn painted_ids(&self, id: QueryId) -> Option<&[u64]> {
        let (index, _, _) = self.live_slot(id)?;
        Some(&self.painted[index].ids)
    }

    #[cfg(test)]
    pub(crate) fn version_of(&self, id: QueryId) -> Option<u64> {
        let (index, _, _) = self.live_slot(id)?;
        Some(self.versions[index])
    }

    #[cfg(test)]
    pub(crate) fn seed_generation(&mut self, bit: u8, generation: u32) {
        self.generations[usize::from(bit)] = generation;
    }
}
