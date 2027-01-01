#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_core::{DbOp, ParentWrite};
use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_query::{AppliedOp, QueryEngine, QuerySpec};
use yomi_storage::{
    EntityParentWrite, EntityWriteOp, ID_MIGRATIONS, SCHEMA_VERSION, StorageError, StoragePort,
    StorageTx, StoreRead, apply_entity_ops,
};

const ITEM: EntityKind = EntityKind(1);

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
        DbOp::Put { key, parent, bytes } => EntityWriteOp::Put {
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
    let ws = yomi_core::WorkingSet::new();
    struct Rows<'a> {
        store: &'a NativeStore,
    }
    impl yomi_query::QueryRows for Rows<'_> {
        fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
            self.store
                .read_tx(|rx| rx.entity_bytes(key.kind.0, key.local_raw))
        }

        fn list_kind(
            &self,
            kind: yomi_id::EntityKind,
        ) -> Result<Vec<yomi_query::ListedRow>, StorageError> {
            let bytes = self.store.read_tx(|rx| rx.entity_bytes(kind.0, 9))?;
            let parent = self.store.read_tx(|rx| rx.entity_parent(kind.0, 9))?;
            Ok(bytes
                .map(|bytes| {
                    vec![yomi_query::ListedRow {
                        local: 9,
                        parent: parent.map(|(kind, local)| EntityKey {
                            kind: EntityKind(kind),
                            local_raw: local,
                        }),
                        rank: 9,
                        bytes,
                    }]
                })
                .unwrap_or_default())
        }
    }
    engine
        .drain_deltas(&ws, &Rows { store: &store }, &mut deltas)
        .unwrap();
    let op = DbOp::Put {
        key: key(9),
        parent: ParentWrite::Set(EntityKey {
            kind: EntityKind(1),
            local_raw: 8,
        }),
        bytes: b"row".to_vec(),
    };
    store
        .write_tx(|tx| compose(tx, &mut engine, &op, false))
        .unwrap();
    assert_eq!(seen(&store), (true, true));
    engine
        .drain_deltas(&ws, &Rows { store: &store }, &mut deltas)
        .unwrap();
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, list);
}
