use slotmap::{DefaultKey, SlotMap};
use yomi_core::WorkingSet;
use yomi_id::EntityKey;
use yomi_storage::StorageError;

use crate::note::{QueryNote, QueryRows};
use crate::spec::{DirtyKey, MAX_QUERIES, QuerySpec};
use crate::{QueryError, QueryId};

#[derive(Clone, Copy, Debug)]
pub(crate) struct QuerySlot {
    spec: QuerySpec,
    pending: bool,
}

/// SlotMap registry of live list, keyed, and KV subscriptions.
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

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn contains(&self, id: QueryId) -> bool {
        self.slots.contains_key(id.0)
    }

    pub fn subscribe(&mut self, spec: QuerySpec) -> Result<QueryId, QueryError> {
        if self.slots.len() >= MAX_QUERIES {
            return Err(QueryError::Full);
        }
        let pending = spec.keyed_key().is_some();
        Ok(QueryId(self.slots.insert(QuerySlot { spec, pending })))
    }

    /// Unknown or stale ids are ignored.
    pub fn unsubscribe(&mut self, id: QueryId) {
        match self.slots.remove(id.0) {
            Some(_) | None => {}
        }
    }

    pub fn note_writes(&mut self, writes: &[DirtyKey]) {
        for slot in self.slots.values_mut() {
            if writes.iter().any(|dirty| slot.spec.hits(*dirty)) {
                slot.pending = true;
            }
        }
    }

    /// Drain pending notes. Keyed queries read the current WorkingSet row, then storage.
    /// F-029 will emit `Delta<Row>` from the same pending set.
    pub fn drain_notes(
        &mut self,
        ws: &WorkingSet,
        rows: &dyn QueryRows,
    ) -> Result<Vec<QueryNote>, StorageError> {
        let mut notes = Vec::new();
        for (key, slot) in self.slots.iter_mut() {
            if !slot.pending {
                continue;
            }
            let spec = slot.spec;
            let bytes = match spec.keyed_key() {
                Some(entity) => read_keyed(ws, rows, entity)?,
                None => None,
            };
            slot.pending = false;
            notes.push(QueryNote {
                id: QueryId(key),
                spec,
                bytes,
            });
        }
        Ok(notes)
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
