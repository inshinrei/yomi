use slotmap::{DefaultKey, SlotMap};
use yomi_core::{DbOp, WorkingSet};
use yomi_id::EntityKey;
use yomi_storage::StorageError;

use crate::note::{QueryNote, QueryRows};
use crate::spec::{MAX_QUERIES, QuerySpec, op_key};
use crate::{QueryError, QueryId};

#[derive(Clone, Copy, Debug)]
pub(crate) struct QuerySlot {
    spec: QuerySpec,
    pending: bool,
}

/// SlotMap registry of live list and keyed subscriptions.
pub struct QueryEngine {
    slots: SlotMap<DefaultKey, QuerySlot>,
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
        }
    }

    /// Every new subscription starts pending so the first drain reports it.
    /// Keyed watches replay the current value. Lists report with empty bytes until F-029.
    pub fn subscribe(&mut self, spec: QuerySpec) -> Result<QueryId, QueryError> {
        if self.slots.len() >= MAX_QUERIES {
            return Err(QueryError::Full);
        }
        Ok(QueryId(self.slots.insert(QuerySlot {
            spec,
            pending: true,
        })))
    }

    /// Unknown or stale ids are ignored.
    pub fn unsubscribe(&mut self, id: QueryId) {
        self.slots.remove(id.0);
    }

    /// Mark queries hit by core `DbOp`s. F-027 scans every live query against
    /// every op (`O(queries × ops)`). F-028 replaces this scan with `DirtyBitset`.
    pub fn note_ops(&mut self, ops: &[DbOp]) {
        for slot in self.slots.values_mut() {
            if ops.iter().any(|op| slot.spec.hits(op_key(op))) {
                slot.pending = true;
            }
        }
    }

    /// Drain pending notes into `out`, which the engine clears first.
    /// Keyed queries read the current WorkingSet row, then storage.
    /// On a storage error, `out` is emptied and every pending flag stays set.
    /// F-029 will emit `Delta<Row>` from the same pending set.
    pub fn drain_notes(
        &mut self,
        ws: &WorkingSet,
        rows: &dyn QueryRows,
        out: &mut Vec<QueryNote>,
    ) -> Result<(), StorageError> {
        out.clear();
        for (key, slot) in &self.slots {
            if !slot.pending {
                continue;
            }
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
        for note in out.iter() {
            if let Some(slot) = self.slots.get_mut(note.id.0) {
                slot.pending = false;
            }
        }
        Ok(())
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
