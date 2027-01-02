use slotmap::{DefaultKey, SlotMap};
use yomi_core::{DbOp, ParentWrite};
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::DirtyBitset;
use yomi_storage::StorageError;

use crate::delta::Delta;
use crate::interest::{BitPool, InterestTable};
use crate::paint::{DrainScratch, LiveRow, MEMBERSHIP_CAP, Painted, diff_delta, load_live};
use crate::rows::QueryRows;
use crate::spec::{MAX_QUERIES, QuerySpec, op_key, op_parent_write};
use crate::window::{ListWindow, PageRequest};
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
    window_bits: DirtyBitset<4>,
    kinds: InterestTable<EntityKind>,
    parents: InterestTable<(EntityKind, EntityKey)>,
    parent_kinds: InterestTable<EntityKind>,
    keys: InterestTable<EntityKey>,
    generations: [u32; MAX_QUERIES],
    versions: [u64; MAX_QUERIES],
    painted: Vec<Painted>,
    windows: Vec<Option<Box<ListWindow>>>,
    scratch: DrainScratch,
    pending: Vec<(usize, QueryId, Vec<LiveRow>)>,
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
            window_bits: DirtyBitset::default(),
            kinds: InterestTable::with_capacity(),
            parents: InterestTable::with_capacity(),
            parent_kinds: InterestTable::with_capacity(),
            keys: InterestTable::with_capacity(),
            generations: [0; MAX_QUERIES],
            versions: [0; MAX_QUERIES],
            painted: vec![Painted::default(); MAX_QUERIES],
            windows: (0..MAX_QUERIES).map(|_| None).collect(),
            scratch: DrainScratch::default(),
            pending: Vec::with_capacity(MAX_QUERIES),
        }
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
            self.windows[index] = match spec {
                QuerySpec::Window { kind, parent, spec } => {
                    self.window_bits.mark(index);
                    Some(Box::new(ListWindow::new(id, kind, parent, spec)))
                }
                QuerySpec::List { .. } | QuerySpec::Key { .. } => None,
            };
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
        self.windows[index] = None;
        self.window_bits.clear(index);
        if self.generations[index] < MAX_GENERATION {
            self.bits.give(slot.bit);
        }
    }

    /// Map `EntityKey` writes onto matching queries.
    ///
    /// A key alone does not name a parent, so every parent-scoped list of that
    /// kind is marked. Kind-wide lists and keyed watches stay exact.
    pub fn mark_dirty(&mut self, keys: &[EntityKey]) {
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
        }
    }

    /// Note writes whose previous stored parent is already known.
    pub fn note_applied(&mut self, ops: &[crate::AppliedOp]) {
        for op in ops {
            self.mark_write(op.key, op.write, op.previous, true);
        }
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
    ///
    /// B5 (`docs/b5-query-ivm.md`) found no IVM vs full re-query crossover at
    /// 40, 200, or 5,000 rows with 10 active queries. In the realistic mix A
    /// wins at every size. In the all-dirty mix the medians tie, and A's p99
    /// is sometimes worse. [`crate::REQUERY_DIRTY_THRESHOLD`] is `None`, so
    /// drain re-reads only dirty queries from committed storage at every size.
    /// List drain scans `(local, rev)` first and fetches bytes only for new or
    /// changed rows.
    pub fn drain_deltas<R: QueryRows + ?Sized>(
        &mut self,
        rows: &R,
        out: &mut Vec<Delta>,
    ) -> Result<(), StorageError> {
        out.clear();
        let mut used = 0;
        for bit in self.dirty.iter_ones() {
            debug_assert!(self.owners[bit].is_some(), "dirty bit without a live owner");
            let Some(key) = self.owners[bit] else {
                continue;
            };
            debug_assert!(self.slots.contains_key(key), "owner missing from slots");
            let Some(slot) = self.slots.get(key) else {
                continue;
            };
            if matches!(slot.spec, QuerySpec::Window { .. }) {
                continue;
            }
            if used == self.pending.len() {
                debug_assert!(self.pending.len() < MAX_QUERIES);
                self.pending
                    .push((bit, slot.id, Vec::with_capacity(MEMBERSHIP_CAP)));
            }
            self.pending[used].0 = bit;
            self.pending[used].1 = slot.id;
            if let Err(err) = load_live(
                slot.spec,
                rows,
                &self.painted[bit],
                &mut self.pending[used].2,
            ) {
                out.clear();
                return Err(err);
            }
            used += 1;
        }
        if let Err(err) = self.refresh_windows(rows) {
            out.clear();
            return Err(err);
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
        self.project_windows(out);
        self.dirty.clear_all();
        Ok(())
    }

    /// Apply a page request on a windowed subscription. The next drain emits the delta.
    pub fn page<R: QueryRows + ?Sized>(
        &mut self,
        id: QueryId,
        rows: &R,
        req: PageRequest,
    ) -> Result<(), StorageError> {
        let Some((index, _, slot)) = self.live_slot(id) else {
            return Ok(());
        };
        if !matches!(slot.spec, QuerySpec::Window { .. }) {
            return Err(StorageError::Constraint);
        }
        let Some(window) = self.windows[index].as_mut() else {
            return Err(StorageError::Corrupt);
        };
        window.apply(rows, req)?;
        self.dirty.mark(index);
        Ok(())
    }

    fn refresh_windows<R: QueryRows + ?Sized>(&mut self, rows: &R) -> Result<(), StorageError> {
        if !self.dirty.intersects(&self.window_bits) {
            return Ok(());
        }
        for bit in self.dirty.iter_ones() {
            if !self.window_bits.contains(bit) {
                continue;
            }
            let Some(window) = self.windows[bit].as_mut() else {
                continue;
            };
            crate::window_load::refresh(window, rows)?;
        }
        Ok(())
    }

    fn project_windows(&mut self, out: &mut Vec<Delta>) {
        if !self.dirty.intersects(&self.window_bits) {
            return;
        }
        for bit in self.dirty.iter_ones() {
            if !self.window_bits.contains(bit) {
                continue;
            }
            let Some(window) = self.windows[bit].as_mut() else {
                continue;
            };
            let version = self.versions[bit].saturating_add(1);
            if let Some(mut delta) = crate::window_project::project(window) {
                delta.version = version;
                out.push(delta);
                self.versions[bit] = version;
            }
        }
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
            QuerySpec::Window {
                kind,
                parent: Some(parent),
                ..
            } => {
                self.parents.insert_bit((kind, parent), bit);
                self.parent_kinds.insert_bit(kind, bit);
            }
            QuerySpec::Window {
                kind, parent: None, ..
            } => self.kinds.insert_bit(kind, bit),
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
            QuerySpec::Window {
                kind,
                parent: Some(parent),
                ..
            } => {
                self.parents.remove_bit((kind, parent), bit);
                self.parent_kinds.remove_bit(kind, bit);
            }
            QuerySpec::Window {
                kind, parent: None, ..
            } => self.kinds.remove_bit(kind, bit),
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
            && self.windows.iter().all(Option::is_none)
            && self.window_bits.iter_ones().next().is_none()
    }

    #[cfg(test)]
    pub(crate) fn painted_ids(&self, id: QueryId) -> Option<&[u64]> {
        let (index, _, _) = self.live_slot(id)?;
        if let Some(window) = self.windows[index].as_ref() {
            return Some(window.painted_ids());
        }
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
