use slotmap::{DefaultKey, SlotMap};
use yomi_core::{DbOp, WorkingSet};
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::DirtyBitset;
use yomi_storage::StorageError;

use crate::interest::{BitPool, InterestTable};
use crate::note::{QueryNote, QueryRows};
use crate::spec::{MAX_QUERIES, QuerySpec, op_key};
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
            keys: InterestTable::with_capacity(),
        }
    }

    /// Every new subscription starts pending so the first drain reports it.
    /// Keyed watches replay the current value. Lists report with empty bytes until F-029.
    pub fn subscribe(&mut self, spec: QuerySpec) -> Result<QueryId, QueryError> {
        if self.slots.len() >= MAX_QUERIES {
            return Err(QueryError::Full);
        }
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

    /// Map `EntityKey` writes onto matching query bits. Unrelated kinds mark nothing.
    pub fn mark_dirty(&mut self, keys: &[EntityKey]) {
        for key in keys {
            self.mark_key(*key);
        }
    }

    /// Mark queries hit by core `DbOp`s through the dirty-bit indexes.
    pub fn note_ops(&mut self, ops: &[DbOp]) {
        for op in ops {
            self.mark_key(op_key(op));
        }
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
            let Some(key) = self.owners[bit] else {
                continue;
            };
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

    fn mark_key(&mut self, key: EntityKey) {
        if let Some(bits) = self.kinds.get(key.kind) {
            mark_all(&mut self.dirty, bits);
        }
        if let Some(bits) = self.keys.get(key) {
            mark_all(&mut self.dirty, bits);
        }
    }

    fn watch(&mut self, spec: QuerySpec, bit: usize) {
        match spec {
            QuerySpec::List { kind } => self.kinds.insert_bit(kind, bit),
            QuerySpec::Key { key } => self.keys.insert_bit(key, bit),
        }
    }

    fn unwatch(&mut self, spec: QuerySpec, bit: usize) {
        match spec {
            QuerySpec::List { kind } => self.kinds.remove_bit(kind, bit),
            QuerySpec::Key { key } => self.keys.remove_bit(key, bit),
        }
    }

    #[cfg(test)]
    pub(crate) fn indexes_are_empty(&self) -> bool {
        self.kinds.is_empty()
            && self.keys.is_empty()
            && self.bits.is_full()
            && self.dirty.iter_ones().next().is_none()
            && self.owners.iter().all(Option::is_none)
    }
}

fn mark_all(dirty: &mut DirtyBitset<4>, interest: DirtyBitset<4>) {
    for bit in interest.iter_ones() {
        dirty.mark(bit);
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
