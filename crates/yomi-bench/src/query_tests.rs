use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::DirtyBitset;
use yomi_query::{ListedRow, MAX_QUERIES, QueryEngine, QueryRows, QuerySpec};
use yomi_storage::StorageError;

use crate::alloc::NoAllocGuard;

struct BenchRows {
    key: EntityKey,
    rev: u64,
    bytes: Vec<u8>,
}

impl QueryRows for BenchRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        if key == self.key {
            Ok(Some(self.bytes.clone()))
        } else {
            Ok(None)
        }
    }

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, StorageError> {
        Ok((key == self.key).then_some(self.rev))
    }

    fn list_entities(
        &self,
        kind: EntityKind,
        _parent: Option<EntityKey>,
        _limit: u32,
    ) -> Result<Vec<ListedRow>, StorageError> {
        if kind == self.key.kind {
            Ok(vec![ListedRow {
                local: self.key.local_raw,
                parent: None,
                rank: self.key.local_raw,
                rev: self.rev,
                bytes: self.bytes.clone(),
            }])
        } else {
            Ok(Vec::new())
        }
    }

    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        if key != self.key {
            return Ok(None);
        }
        out.clear();
        out.extend_from_slice(&self.bytes);
        Ok(Some(self.rev))
    }

    fn visit_entities(
        &self,
        kind: EntityKind,
        _parent: Option<EntityKey>,
        _limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), StorageError> {
        if kind == self.key.kind {
            visit(self.key.local_raw, self.rev, &self.bytes);
        }
        Ok(())
    }

    fn entity_order(&self, _key: EntityKey) -> Result<Option<(u64, u64)>, StorageError> {
        Err(StorageError::Unsupported)
    }

    fn visit_page_stamps(
        &self,
        _kind: EntityKind,
        _parent: Option<EntityKey>,
        _scan: yomi_storage::PageScan,
        _limit: u32,
        _visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        Err(StorageError::Unsupported)
    }

    fn entity_parent(&self, _key: EntityKey) -> Result<Option<EntityKey>, StorageError> {
        Err(StorageError::Unsupported)
    }
}

fn query_mark_dirty_mutation_site() {}

fn key(kind: u16, id: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(kind),
        local_raw: id,
    }
}

#[test]
fn mark_dirty_allocates_nothing() {
    let mut engine = QueryEngine::new();
    let third = MAX_QUERIES / 3;
    for i in 0..third {
        engine
            .subscribe(QuerySpec::List {
                kind: EntityKind(i as u16),
                parent: None,
            })
            .unwrap();
        engine
            .subscribe(QuerySpec::List {
                kind: EntityKind(1),
                parent: Some(key(9, i as u64)),
            })
            .unwrap();
        engine
            .subscribe(QuerySpec::Key {
                key: key(1_000, i as u64),
            })
            .unwrap();
    }
    engine
        .subscribe(QuerySpec::Key {
            key: key(1_000, 999),
        })
        .unwrap();
    let keys = [
        key(0, 1),
        key(7, 3),
        key(1_000, 0),
        key(1_000, 9),
        key(2_000, 1),
    ];
    let ops = [
        DbOp::Put {
            key: key(0, 1),
            parent: yomi_core::ParentWrite::Keep,
            rank: yomi_core::RankWrite::Keep,
            bytes: b"a".to_vec(),
        },
        DbOp::Put {
            key: key(1, 4),
            parent: yomi_core::ParentWrite::Set(key(9, 2)),
            rank: yomi_core::RankWrite::Keep,
            bytes: b"move".to_vec(),
        },
        DbOp::Delete { key: key(1_000, 0) },
        DbOp::Put {
            key: key(2_000, 1),
            parent: yomi_core::ParentWrite::Keep,
            rank: yomi_core::RankWrite::Keep,
            bytes: b"b".to_vec(),
        },
    ];
    let mut left = DirtyBitset::<4>::default();
    let mut right = DirtyBitset::<4>::default();
    left.mark(0);
    left.mark(255);
    right.mark(255);
    {
        let _guard = NoAllocGuard::new();
        query_mark_dirty_mutation_site();
        for _ in 0..500 {
            engine.mark_dirty(&keys);
            engine.note_ops(&ops);
            assert!(left.intersects(&right));
        }
    }
}

/// Engine-only proof. `BenchRows` fills caller buffers and does not stand in
/// for the SQLite stores.
#[test]
fn bench_rows_steady_state_drain_allocates_nothing() {
    let watched = key(1, 7);
    let rows = BenchRows {
        key: watched,
        rev: 1,
        bytes: b"same".to_vec(),
    };
    let mut engine = QueryEngine::new();
    engine.subscribe(QuerySpec::Key { key: watched }).unwrap();
    let mut deltas = Vec::with_capacity(4);
    engine.drain_deltas(&rows, &mut deltas).unwrap();
    engine.mark_dirty(&[watched]);
    engine.drain_deltas(&rows, &mut deltas).unwrap();
    {
        let _guard = NoAllocGuard::new();
        engine.mark_dirty(&[watched]);
        engine.drain_deltas(&rows, &mut deltas).unwrap();
        assert!(deltas.is_empty());
    }
}

#[test]
fn note_applied_and_note_ops_allocate_nothing() {
    let mut engine = QueryEngine::new();
    engine.subscribe(QuerySpec::Key { key: key(1, 7) }).unwrap();
    engine
        .subscribe(QuerySpec::List {
            kind: EntityKind(1),
            parent: None,
        })
        .unwrap();
    let ops = [DbOp::Put {
        key: key(1, 7),
        parent: yomi_core::ParentWrite::Keep,
        rank: yomi_core::RankWrite::Keep,
        bytes: b"a".to_vec(),
    }];
    let applied = [yomi_query::AppliedOp {
        key: key(1, 7),
        write: yomi_core::ParentWrite::Keep,
        previous: None,
    }];
    {
        let _guard = NoAllocGuard::new();
        for _ in 0..500 {
            engine.note_ops(&ops);
            engine.note_applied(&applied);
        }
    }
}
