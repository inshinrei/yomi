#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_core::{DbOp, ParentWrite};
use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_query::{AppliedOp, QueryEngine, QuerySpec};
use yomi_storage::{
    EntityParentWrite, EntityWriteOp, ID_MIGRATIONS, SCHEMA_VERSION, StorageError, StoragePort,
    StorageTx, apply_entity_ops,
};

const ITEM: EntityKind = EntityKind(1);

struct StoreRows<'a>(&'a dyn yomi_storage::StoreRead);

impl yomi_query::QueryRows for StoreRows<'_> {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        self.0.entity_bytes(key.kind.0, key.local_raw)
    }

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, StorageError> {
        self.0.entity_rev(key.kind.0, key.local_raw)
    }

    fn list_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<yomi_query::ListedRow>, StorageError> {
        yomi_query::QueryRows::list_entities(self.0, kind, parent, limit)
    }

    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        self.0.entity_row_into(key.kind.0, key.local_raw, out)
    }

    fn visit_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_entities(kind.0, parent, limit, visit)
    }

    fn visit_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64),
    ) -> Result<(), StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_stamps(kind.0, parent, limit, visit)
    }

    fn entity_order(&self, key: EntityKey) -> Result<Option<(u64, u64)>, StorageError> {
        self.0.entity_order(key.kind.0, key.local_raw)
    }

    fn visit_page_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        scan: yomi_storage::PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_page_stamps(kind.0, parent, scan, limit, visit)
    }

    fn entity_parent(&self, key: EntityKey) -> Result<Option<EntityKey>, StorageError> {
        Ok(self
            .0
            .entity_parent(key.kind.0, key.local_raw)?
            .map(|(kind, local)| EntityKey {
                kind: EntityKind(kind),
                local_raw: local,
            }))
    }
}

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: ITEM,
        local_raw: local,
    }
}

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-apply-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn open_migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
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

fn compose(
    tx: &mut dyn StorageTx,
    engine: &mut QueryEngine,
    op: &DbOp,
    crash_before_enqueue: bool,
) -> Result<(), StorageError> {
    let storage = [to_storage(op)];
    let mut noted = None;
    apply_entity_ops(tx, &storage, |applied, stored| {
        let key = match *applied {
            EntityWriteOp::Put { kind, local, .. } | EntityWriteOp::Delete { kind, local } => {
                EntityKey {
                    kind: EntityKind(kind),
                    local_raw: local,
                }
            }
        };
        let write = match op {
            DbOp::Put { parent, .. } => *parent,
            DbOp::Delete { .. } => ParentWrite::Keep,
        };
        noted = Some(AppliedOp {
            key,
            write,
            previous: stored.previous.map(|(kind, local)| EntityKey {
                kind: EntityKind(kind),
                local_raw: local,
            }),
        });
    })?;
    if crash_before_enqueue {
        return Err(StorageError::Io);
    }
    let target = key(9);
    let payload = LocalPayload::encode(1, target, &[]).map_err(|_| StorageError::Constraint)?;
    OutboxWorker::enqueue_in_tx(tx, target, 1, &payload, 11)?;
    if let Some(note) = noted {
        engine.note_applied(&[note]);
    }
    Ok(())
}

fn seen(store: &NativeStore) -> (bool, bool) {
    store
        .read_tx(|rx| {
            Ok((
                rx.entity_bytes(ITEM.0, 9)?.is_some(),
                rx.outbox_count()? > 0,
            ))
        })
        .unwrap()
}

#[test]
fn crash_between_apply_and_enqueue_leaves_neither_row() {
    let path = scratch("crash");
    let mut store = open_migrated(&path);
    let mut engine = QueryEngine::new();
    engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .unwrap();
    let op = DbOp::Put {
        key: key(9),
        parent: ParentWrite::Set(EntityKey {
            kind: EntityKind(1),
            local_raw: 8,
        }),
        rank: yomi_core::RankWrite::Keep,
        bytes: b"row".to_vec(),
    };
    store
        .crash_before_commit(|tx| compose(tx, &mut engine, &op, true))
        .unwrap_err();
    drop(store);
    let store = open_migrated(&path);
    assert_eq!(seen(&store), (false, false));
}

#[test]
fn apply_and_enqueue_commit_together() {
    let path = scratch("commit");
    let mut store = open_migrated(&path);
    let mut engine = QueryEngine::new();
    let list = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .unwrap();
    let mut deltas = Vec::new();
    store
        .read_tx(|rx| {
            engine.drain_deltas(&StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .unwrap();
    let op = DbOp::Put {
        key: key(9),
        parent: ParentWrite::Set(EntityKey {
            kind: EntityKind(1),
            local_raw: 8,
        }),
        rank: yomi_core::RankWrite::Keep,
        bytes: b"row".to_vec(),
    };
    store
        .write_tx(|tx| compose(tx, &mut engine, &op, false))
        .unwrap();
    assert_eq!(seen(&store), (true, true));
    store
        .read_tx(|rx| {
            engine.drain_deltas(&StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, list);
}

#[test]
fn keyed_and_list_see_a_row_only_after_commit() {
    let path = scratch("drain-order");
    let mut store = open_migrated(&path);
    let mut engine = QueryEngine::new();
    let list = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .unwrap();
    let keyed = engine.subscribe(QuerySpec::Key { key: key(9) }).unwrap();
    let mut deltas = Vec::new();
    store
        .read_tx(|rx| {
            engine.drain_deltas(&StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .unwrap();
    let op = DbOp::Put {
        key: key(9),
        parent: ParentWrite::Set(EntityKey {
            kind: EntityKind(1),
            local_raw: 8,
        }),
        rank: yomi_core::RankWrite::Keep,
        bytes: b"row".to_vec(),
    };
    engine.mark_dirty(&[key(9)]);
    store
        .read_tx(|rx| {
            engine.drain_deltas(&StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .unwrap();
    assert!(deltas.is_empty());
    store
        .write_tx(|tx| compose(tx, &mut engine, &op, false))
        .unwrap();
    store
        .read_tx(|rx| {
            engine.drain_deltas(&StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(deltas.len(), 2);
    assert!(deltas.iter().any(|delta| delta.query_id == list));
    assert!(deltas.iter().any(|delta| delta.query_id == keyed));
}
