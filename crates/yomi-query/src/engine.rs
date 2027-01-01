use slotmap::{DefaultKey, SlotMap};
use yomi_core::{DbOp, WorkingSet};
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::DirtyBitset;
use yomi_storage::StorageError;

use crate::interest::{BitPool, InterestTable};
use crate::note::{QueryNote, QueryRows};
use crate::spec::{MAX_QUERIES, QuerySpec, op_key, op_parent};
use crate::{QueryError, QueryId};

#[derive(Clone, Copy, Debug)]
pub(crate) struct QuerySlot {
    spec: QuerySpec,
    bit: u8,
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
        }
    }

    /// Every new subscription starts pending so the first drain reports it.
    /// Keyed watches replay the current value. Lists report with empty bytes until F-029.
    pub fn subscribe(&mut self, spec: QuerySpec) -> Result<QueryId, QueryError> {
        let Some(bit) = self.bits.take() else {
            return Err(QueryError::Full);
        };
        let key = self.slots.insert(QuerySlot { spec, bit });
        self.owners[usize::from(bit)] = Some(key);
        self.watch(spec, usize::from(bit));
        self.dirty.mark(usize::from(bit));
        Ok(QueryId(key))
    }

    /// Unknown or stale ids are ignored. The query bit is cleared before reuse.
    pub fn unsubscribe(&mut self, id: QueryId) {
        let Some(slot) = self.slots.remove(id.0) else {
            return;
        };
        self.unwatch(slot.spec, usize::from(slot.bit));
        self.dirty.clear(usize::from(slot.bit));
        self.owners[usize::from(slot.bit)] = None;
        self.bits.give(slot.bit);
    }

    /// Map `EntityKey` writes onto matching queries.
    ///
    /// A key alone does not name a parent, so every parent-scoped list of that
    /// kind is marked. Kind-wide lists and keyed watches stay exact.
    pub fn mark_dirty(&mut self, keys: &[EntityKey]) {
        for key in keys {
            self.mark_write(*key, None, None, true);
        }
    }

    /// Mark queries hit by core `DbOp`s through the dirty-bit indexes.
    ///
    /// A missing parent over-approximates: every parent-scoped list of that
    /// kind is marked. A `Put` through this path also over-approximates,
    /// because the old parent is unknown until [`crate::apply_and_note`]
    /// reads the stored row.
    pub fn note_ops(&mut self, ops: &[DbOp]) {
        for op in ops {
            let unknown_previous = matches!(op, DbOp::Put { .. });
            self.mark_write(op_key(op), op_parent(op), None, unknown_previous);
        }
    }

    pub(crate) fn note_applied(
        &mut self,
        key: EntityKey,
        parent: Option<EntityKey>,
        previous_parent: Option<EntityKey>,
    ) {
        self.mark_write(key, parent, previous_parent, false);
    }

    /// Drain pending notes into `out`, which the engine clears first.
    /// Keyed queries read the current WorkingSet row, then storage.
    /// On a storage error, `out` is emptied and every dirty bit stays set.
    /// F-029 will emit `Delta<Row>` from the same pending set.
    pub fn drain_notes(
        &mut self,
        ws: &WorkingSet,
        rows: &dyn QueryRows,
        out: &mut Vec<QueryNote>,
    ) -> Result<(), StorageError> {
        out.clear();
        for bit in self.dirty.iter_ones() {
            debug_assert!(self.owners[bit].is_some(), "dirty bit without a live owner");
            let Some(key) = self.owners[bit] else {
                continue;
            };
            debug_assert!(self.slots.contains_key(key), "owner missing from slots");
            let Some(slot) = self.slots.get(key) else {
                continue;
            };
            let spec = slot.spec;
            let bytes = match spec.keyed_key() {
                Some(entity) => match read_keyed(ws, rows, entity) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        out.clear();
                        return Err(err);
                    }
                },
                None => None,
            };
            out.push(QueryNote {
                id: QueryId(key),
                spec,
                bytes,
            });
        }
        self.dirty.clear_all();
        Ok(())
    }

    fn mark_write(
        &mut self,
        key: EntityKey,
        parent: Option<EntityKey>,
        previous_parent: Option<EntityKey>,
        unknown_previous: bool,
    ) {
        if let Some(bits) = self.kinds.get(key.kind) {
            self.dirty.union_with(&bits);
        }
        if parent.is_none() || unknown_previous {
            if let Some(bits) = self.parent_kinds.get(key.kind) {
                self.dirty.union_with(&bits);
            }
        } else {
            if let Some(parent) = parent
                && let Some(bits) = self.parents.get((key.kind, parent))
            {
                self.dirty.union_with(&bits);
            }
            if let Some(previous) = previous_parent
                && Some(previous) != parent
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
    }
}

fn read_keyed(
    ws: &WorkingSet,
    rows: &dyn QueryRows,
    key: EntityKey,
) -> Result<Option<Vec<u8>>, StorageError> {
    if let Some(row) = ws.get(key) {
        return Ok(Some(row.payload().to_vec()));
    }
    rows.entity_bytes(key)
}
