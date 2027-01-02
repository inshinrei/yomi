#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::PathBuf;

use yomi_apple::NativeStore;
use yomi_core::{ParentWrite, RankWrite};
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{AppliedOp, QueryEngine, QuerySpec};
use yomi_storage::{
    EntityParentWrite, EntityRankWrite, EntityWriteOp, ID_MIGRATIONS, SCHEMA_VERSION, StoragePort,
    apply_entity_ops,
};

const ITEM: EntityKind = EntityKind(1);

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-delta-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn open(tag: &str) -> NativeStore {
    let path = scratch(tag);
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

fn drain(engine: &mut QueryEngine, store: &NativeStore) -> Vec<yomi_query::Delta> {
    let mut deltas = Vec::new();
    store
        .read_tx(|rx| {
            engine.drain_deltas(&StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .unwrap();
    deltas
}

fn apply(
    store: &mut NativeStore,
    engine: &mut QueryEngine,
    op: EntityWriteOp<'_>,
    write: ParentWrite,
) {
    store
        .write_tx(|tx| {
            apply_entity_ops(tx, &[op], |applied, stored| {
                let key = match *applied {
                    EntityWriteOp::Put { kind, local, .. }
                    | EntityWriteOp::Delete { kind, local } => EntityKey {
                        kind: EntityKind(kind),
                        local_raw: local,
                    },
                };
                engine.note_applied(&[AppliedOp {
                    key,
                    write,
                    previous: stored.previous.map(|(kind, local)| key_of(kind, local)),
                }]);
            })
        })
        .unwrap();
}

struct StoreRows<'a>(&'a dyn yomi_storage::StoreRead);

impl yomi_query::QueryRows for StoreRows<'_> {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, yomi_storage::StorageError> {
        self.0.entity_bytes(key.kind.0, key.local_raw)
    }

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, yomi_storage::StorageError> {
        self.0.entity_rev(key.kind.0, key.local_raw)
    }

    fn list_entities(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<yomi_query::ListedRow>, yomi_storage::StorageError> {
        yomi_query::QueryRows::list_entities(self.0, kind, parent, limit)
    }

    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, yomi_storage::StorageError> {
        self.0.entity_row_into(key.kind.0, key.local_raw, out)
    }

    fn visit_entities(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_entities(kind.0, parent, limit, visit)
    }

    fn visit_stamps(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_stamps(kind.0, parent, limit, visit)
    }

    fn entity_order(
        &self,
        key: EntityKey,
    ) -> Result<Option<(u64, u64)>, yomi_storage::StorageError> {
        self.0.entity_order(key.kind.0, key.local_raw)
    }

    fn visit_page_stamps(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<EntityKey>,
        scan: yomi_storage::PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_page_stamps(kind.0, parent, scan, limit, visit)
    }

    fn entity_parent(
        &self,
        key: EntityKey,
    ) -> Result<Option<EntityKey>, yomi_storage::StorageError> {
        Ok(self
            .0
            .entity_parent(key.kind.0, key.local_raw)?
            .map(|(kind, local)| EntityKey {
                kind: yomi_id::EntityKind(kind),
                local_raw: local,
            }))
    }
}

fn key_of(kind: u16, local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(kind),
        local_raw: local,
    }
}

#[test]
fn native_sqlite_list_deltas_cover_edit_reorder_delete_and_parent() {
    let mut store = open("e2e");
    let parent = EntityKey {
        kind: EntityKind(9),
        local_raw: 1,
    };
    apply(
        &mut store,
        &mut QueryEngine::new(),
        EntityWriteOp::Put {
            kind: 1,
            local: 1,
            parent: EntityParentWrite::Set { kind: 9, local: 1 },
            rank: EntityRankWrite::Keep,
            bytes: b"a",
        },
        ParentWrite::Set(parent),
    );
    apply(
        &mut store,
        &mut QueryEngine::new(),
        EntityWriteOp::Put {
            kind: 1,
            local: 2,
            parent: EntityParentWrite::Set { kind: 9, local: 1 },
            rank: EntityRankWrite::Keep,
            bytes: b"b",
        },
        ParentWrite::Set(parent),
    );

    let mut engine = QueryEngine::new();
    engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .unwrap();
    let scoped = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent),
        })
        .unwrap();
    drain(&mut engine, &store);

    apply(
        &mut store,
        &mut engine,
        EntityWriteOp::Put {
            kind: 1,
            local: 2,
            parent: EntityParentWrite::Keep,
            rank: EntityRankWrite::Keep,
            bytes: b"b2",
        },
        ParentWrite::Keep,
    );
    let edit = drain(&mut engine, &store);
    assert!(edit.iter().all(|delta| delta.order.is_none()));
    assert!(
        edit.iter().any(|delta| {
            delta.upserted.len() == 1 && delta.upserted[0].value.as_slice() == b"b2"
        })
    );

    apply(
        &mut store,
        &mut engine,
        EntityWriteOp::Put {
            kind: 1,
            local: 1,
            parent: EntityParentWrite::Keep,
            rank: EntityRankWrite::Set(9),
            bytes: b"a",
        },
        ParentWrite::Keep,
    );
    let reorder = drain(&mut engine, &store);
    assert!(reorder.iter().any(|delta| {
        delta.order.as_deref() == Some([2, 1].as_slice())
            && delta.upserted.iter().any(|row| row.local == 1)
    }));

    apply(
        &mut store,
        &mut engine,
        EntityWriteOp::Delete { kind: 1, local: 2 },
        ParentWrite::Keep,
    );
    let deleted = drain(&mut engine, &store);
    assert!(deleted.iter().any(|delta| delta.removed.as_slice() == [2]));

    apply(
        &mut store,
        &mut engine,
        EntityWriteOp::Put {
            kind: 1,
            local: 3,
            parent: EntityParentWrite::Set { kind: 9, local: 1 },
            rank: EntityRankWrite::Keep,
            bytes: b"c",
        },
        ParentWrite::Set(parent),
    );
    let parent_delta = drain(&mut engine, &store);
    assert!(
        parent_delta.iter().any(
            |delta| delta.query_id == scoped && delta.upserted.iter().any(|row| row.local == 3)
        )
    );
    apply(
        &mut store,
        &mut engine,
        EntityWriteOp::Put {
            kind: 1,
            local: 1,
            parent: EntityParentWrite::Keep,
            rank: EntityRankWrite::Keep,
            bytes: b"z",
        },
        ParentWrite::Keep,
    );
    let same_len = drain(&mut engine, &store);
    assert!(same_len.iter().any(|delta| {
        delta
            .upserted
            .iter()
            .any(|row| row.value.as_slice() == b"z")
    }));
    let _ = RankWrite::Keep;
}
