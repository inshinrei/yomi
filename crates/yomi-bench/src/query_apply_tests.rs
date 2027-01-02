#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::PathBuf;

use yomi_apple::NativeStore;
use yomi_core::{DbOp, ParentWrite, RankWrite};
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{AppliedOp, QueryEngine, QuerySpec};
use yomi_storage::{
    EntityParentWrite, EntityWriteOp, ID_MIGRATIONS, SCHEMA_VERSION, StoragePort, apply_entity_ops,
};

const ITEM: EntityKind = EntityKind(1);

fn key(kind: EntityKind, id: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: id,
    }
}

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-apply-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn drain(engine: &mut QueryEngine, store: &NativeStore) -> Vec<yomi_query::Delta> {
    let mut deltas = Vec::new();
    store
        .read_tx(|rx| {
            engine.drain_deltas(&StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .expect("drain");
    deltas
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

fn to_storage(op: &DbOp) -> EntityWriteOp<'_> {
    match op {
        DbOp::Put {
            key,
            parent,
            rank,
            bytes,
        } => EntityWriteOp::Put {
            kind: key.kind.0,
            local: key.local_raw,
            parent: match parent {
                ParentWrite::Keep => EntityParentWrite::Keep,
                ParentWrite::Set(parent) => EntityParentWrite::Set {
                    kind: parent.kind.0,
                    local: parent.local_raw,
                },
                ParentWrite::Clear => EntityParentWrite::Clear,
            },
            rank: match rank {
                yomi_core::RankWrite::Keep => yomi_storage::EntityRankWrite::Keep,
                yomi_core::RankWrite::Set(rank) => yomi_storage::EntityRankWrite::Set(*rank),
            },
            bytes,
        },
        DbOp::Delete { key } => EntityWriteOp::Delete {
            kind: key.kind.0,
            local: key.local_raw,
        },
    }
}

fn apply_and_note(
    tx: &mut dyn yomi_storage::StorageTx,
    engine: &mut QueryEngine,
    ops: &[DbOp],
) -> Result<(), yomi_storage::StorageError> {
    let storage: Vec<_> = ops.iter().map(to_storage).collect();
    let mut noted = Vec::new();
    apply_entity_ops(tx, &storage, |op, stored| {
        let (entity, write) = match *op {
            EntityWriteOp::Put {
                kind,
                local,
                parent,
                ..
            } => (
                key(EntityKind(kind), local),
                match parent {
                    EntityParentWrite::Keep => ParentWrite::Keep,
                    EntityParentWrite::Set { kind, local } => {
                        ParentWrite::Set(key(EntityKind(kind), local))
                    }
                    EntityParentWrite::Clear => ParentWrite::Clear,
                },
            ),
            EntityWriteOp::Delete { kind, local } => {
                (key(EntityKind(kind), local), ParentWrite::Keep)
            }
        };
        noted.push(AppliedOp {
            key: entity,
            write,
            previous: stored
                .previous
                .map(|(kind, local)| key(EntityKind(kind), local)),
        });
    })?;
    engine.note_applied(&noted);
    Ok(())
}

fn open(tag: &str) -> NativeStore {
    let path = scratch(tag);
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[test]
fn native_keep_clear_and_set_update_parent_lists() {
    let mut store = open("native");
    let parent_a = key(EntityKind(9), 1);
    let parent_b = key(EntityKind(9), 2);
    let child = key(ITEM, 10);
    store
        .write_tx(|tx| {
            tx.put_entity(
                child.kind.0,
                child.local_raw,
                b"a",
                EntityParentWrite::Set {
                    kind: parent_a.kind.0,
                    local: parent_a.local_raw,
                },
                yomi_storage::EntityRankWrite::Keep,
            )
        })
        .unwrap();

    let mut engine = QueryEngine::new();
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .unwrap();
    let list_b = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_b),
        })
        .unwrap();
    drain(&mut engine, &store);

    store
        .write_tx(|tx| {
            apply_and_note(
                tx,
                &mut engine,
                &[DbOp::Put {
                    key: child,
                    parent: ParentWrite::Keep,
                    rank: RankWrite::Keep,
                    bytes: b"keep".to_vec(),
                }],
            )
        })
        .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.entity_parent(child.kind.0, child.local_raw))
            .unwrap(),
        Some((parent_a.kind.0, parent_a.local_raw))
    );
    let notes = drain(&mut engine, &store);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].query_id, list_a);

    store
        .write_tx(|tx| {
            apply_and_note(
                tx,
                &mut engine,
                &[DbOp::Put {
                    key: child,
                    parent: ParentWrite::Set(parent_b),
                    rank: RankWrite::Keep,
                    bytes: b"set".to_vec(),
                }],
            )
        })
        .unwrap();
    let notes = drain(&mut engine, &store);
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().any(|note| note.query_id == list_a));
    assert!(notes.iter().any(|note| note.query_id == list_b));

    store
        .write_tx(|tx| {
            apply_and_note(
                tx,
                &mut engine,
                &[DbOp::Put {
                    key: child,
                    parent: ParentWrite::Clear,
                    rank: RankWrite::Keep,
                    bytes: b"clear".to_vec(),
                }],
            )
        })
        .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.entity_parent(child.kind.0, child.local_raw))
            .unwrap(),
        None
    );
    let notes = drain(&mut engine, &store);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].query_id, list_b);
}
