use yomi_core::WorkingSet;
use yomi_id::{EntityKey, EntityKind};
use yomi_storage::StorageError;

use crate::{Delta, ListedRow, QueryEngine, QueryRows};

pub(crate) struct MemRows {
    rows: Vec<(EntityKey, Option<EntityKey>, u64, Vec<u8>)>,
    fail: Option<EntityKey>,
    fail_list: Option<EntityKind>,
}

impl MemRows {
    pub(crate) fn new() -> Self {
        Self {
            rows: Vec::new(),
            fail: None,
            fail_list: None,
        }
    }

    pub(crate) fn put(&mut self, key: EntityKey, bytes: &[u8]) {
        self.put_ranked(key, None, key.local_raw, bytes);
    }

    pub(crate) fn put_ranked(
        &mut self,
        key: EntityKey,
        parent: Option<EntityKey>,
        rank: u64,
        bytes: &[u8],
    ) {
        if let Some(slot) = self.rows.iter_mut().find(|(held, _, _, _)| *held == key) {
            slot.1 = parent;
            slot.2 = rank;
            slot.3 = bytes.to_vec();
            return;
        }
        self.rows.push((key, parent, rank, bytes.to_vec()));
    }

    pub(crate) fn delete(&mut self, key: EntityKey) {
        self.rows.retain(|(held, _, _, _)| *held != key);
    }

    pub(crate) fn fail_key(&mut self, key: EntityKey) {
        self.fail = Some(key);
    }

    pub(crate) fn fail_list(&mut self, kind: EntityKind) {
        self.fail_list = Some(kind);
    }

    pub(crate) fn clear_fail(&mut self) {
        self.fail = None;
        self.fail_list = None;
    }
}

impl QueryRows for MemRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        if self.fail == Some(key) {
            return Err(StorageError::Io);
        }
        Ok(self
            .rows
            .iter()
            .find(|(held, _, _, _)| *held == key)
            .map(|(_, _, _, bytes)| bytes.clone()))
    }

    fn list_kind(&self, kind: EntityKind) -> Result<Vec<ListedRow>, StorageError> {
        if self.fail_list == Some(kind) {
            return Err(StorageError::Io);
        }
        Ok(self
            .rows
            .iter()
            .filter(|(key, _, _, _)| key.kind == kind)
            .map(|(key, parent, rank, bytes)| ListedRow {
                local: key.local_raw,
                parent: *parent,
                rank: *rank,
                bytes: bytes.clone(),
            })
            .collect())
    }
}

pub(crate) fn key(kind: EntityKind, id: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: id,
    }
}

pub(crate) fn drain(engine: &mut QueryEngine, ws: &WorkingSet, rows: &MemRows) -> Vec<Delta> {
    let mut deltas = Vec::new();
    engine.drain_deltas(ws, rows, &mut deltas).expect("drain");
    deltas
}

pub(crate) fn only(deltas: &[Delta]) -> &Delta {
    assert_eq!(deltas.len(), 1);
    &deltas[0]
}
