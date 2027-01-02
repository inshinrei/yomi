use yomi_id::{EntityKey, EntityKind};
use yomi_storage::StorageError;

use crate::{Delta, ListedRow, QueryEngine, QueryRows};
use yomi_storage::PageScan;

struct MemRow {
    key: EntityKey,
    parent: Option<EntityKey>,
    rank: u64,
    rev: u64,
    bytes: Vec<u8>,
}

pub(crate) struct MemRows {
    rows: Vec<MemRow>,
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
        if let Some(slot) = self.rows.iter_mut().find(|row| row.key == key) {
            slot.parent = parent;
            slot.rank = rank;
            slot.rev = slot.rev.saturating_add(1);
            slot.bytes = bytes.to_vec();
            return;
        }
        self.rows.push(MemRow {
            key,
            parent,
            rank,
            rev: 1,
            bytes: bytes.to_vec(),
        });
    }

    pub(crate) fn delete(&mut self, key: EntityKey) {
        self.rows.retain(|row| row.key != key);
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
            .find(|row| row.key == key)
            .map(|row| row.bytes.clone()))
    }

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, StorageError> {
        if self.fail == Some(key) {
            return Err(StorageError::Io);
        }
        Ok(self
            .rows
            .iter()
            .find(|row| row.key == key)
            .map(|row| row.rev))
    }

    fn list_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<ListedRow>, StorageError> {
        if self.fail_list == Some(kind) {
            return Err(StorageError::Io);
        }
        let mut rows: Vec<ListedRow> = self
            .rows
            .iter()
            .filter(|row| {
                row.key.kind == kind && parent.is_none_or(|wanted| row.parent == Some(wanted))
            })
            .map(|row| ListedRow {
                local: row.key.local_raw,
                parent: row.parent,
                rank: row.rank,
                rev: row.rev,
                bytes: row.bytes.clone(),
            })
            .collect();
        rows.sort_by_key(|row| (row.rank, row.local));
        rows.truncate(limit as usize);
        Ok(rows)
    }

    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        if self.fail == Some(key) {
            return Err(StorageError::Io);
        }
        let Some(row) = self.rows.iter().find(|row| row.key == key) else {
            return Ok(None);
        };
        out.clear();
        out.extend_from_slice(&row.bytes);
        Ok(Some(row.rev))
    }

    fn visit_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), StorageError> {
        if self.fail_list == Some(kind) {
            return Err(StorageError::Io);
        }
        let mut order: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                row.key.kind == kind && parent.is_none_or(|wanted| row.parent == Some(wanted))
            })
            .map(|(index, _)| index)
            .collect();
        order.sort_by_key(|index| (self.rows[*index].rank, self.rows[*index].key.local_raw));
        for index in order.into_iter().take(limit as usize) {
            let row = &self.rows[index];
            visit(row.key.local_raw, row.rev, &row.bytes);
        }
        Ok(())
    }

    fn entity_parent(&self, key: EntityKey) -> Result<Option<EntityKey>, StorageError> {
        Ok(self
            .rows
            .iter()
            .find(|row| row.key == key)
            .and_then(|row| row.parent))
    }

    fn entity_order(&self, key: EntityKey) -> Result<Option<(u64, u64)>, StorageError> {
        if self.fail == Some(key) {
            return Err(StorageError::Io);
        }
        Ok(self
            .rows
            .iter()
            .find(|row| row.key == key)
            .map(|row| (row.rank, row.rev)))
    }

    fn visit_page_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        scan: PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        if self.fail_list == Some(kind) {
            return Err(StorageError::Io);
        }
        let mut order: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                row.key.kind == kind && parent.is_none_or(|wanted| row.parent == Some(wanted))
            })
            .map(|(index, _)| index)
            .collect();
        order.sort_by_key(|index| (self.rows[*index].rank, self.rows[*index].key.local_raw));
        match scan {
            PageScan::Latest => {
                for index in order.into_iter().rev().take(limit as usize) {
                    let row = &self.rows[index];
                    visit(row.key.local_raw, row.rank, row.rev);
                }
            }
            PageScan::OlderThan { rank, local } => {
                let mut seen = 0;
                for index in order.into_iter().rev() {
                    let row = &self.rows[index];
                    if (row.rank, row.key.local_raw) < (rank, local) {
                        visit(row.key.local_raw, row.rank, row.rev);
                        seen += 1;
                        if seen >= limit {
                            break;
                        }
                    }
                }
            }
            PageScan::NewerThan { rank, local } => {
                let mut seen = 0;
                for index in order {
                    let row = &self.rows[index];
                    if (row.rank, row.key.local_raw) > (rank, local) {
                        visit(row.key.local_raw, row.rank, row.rev);
                        seen += 1;
                        if seen >= limit {
                            break;
                        }
                    }
                }
            }
            PageScan::Between {
                lo_rank,
                lo_local,
                hi_rank,
                hi_local,
            } => {
                let mut seen = 0;
                for index in order {
                    let row = &self.rows[index];
                    let key = (row.rank, row.key.local_raw);
                    if key >= (lo_rank, lo_local) && key <= (hi_rank, hi_local) {
                        visit(row.key.local_raw, row.rank, row.rev);
                        seen += 1;
                        if seen >= limit {
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn key(kind: EntityKind, id: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: id,
    }
}

pub(crate) fn drain(engine: &mut QueryEngine, rows: &MemRows) -> Vec<Delta> {
    let mut deltas = Vec::new();
    engine.drain_deltas(rows, &mut deltas).expect("drain");
    deltas
}

pub(crate) fn only(deltas: &[Delta]) -> &Delta {
    assert_eq!(deltas.len(), 1);
    &deltas[0]
}
