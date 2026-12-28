use std::path::Path;

use yomi_storage::{
    ID_MIGRATIONS, IdRow, OUTBOX_FAILED_SQL, OUTBOX_READY_SQL, OUTBOX_WAITING_SQL, RemoteShape,
    SCHEMA_VERSION, StoragePort,
};

use super::store::NativeStore;
use super::tests_blob::scratch;
use super::tests_tx::explain;

#[test]
fn v2_rows_survive_the_outbox_migration() {
    let path = scratch("v2-outbox");
    let mut store = NativeStore::open(&path, 2).unwrap();
    store.run_migrations(2, &ID_MIGRATIONS[..2]).unwrap();
    store
        .write_tx(|tx| {
            tx.insert_id(&IdRow {
                kind: 1,
                local: 7,
                shape: RemoteShape::Int64,
                parent_kind: 0,
                parent_local: 0,
                remote_int: 70,
                remote_text: String::new(),
            })?;
            Ok(())
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.id_by_local(1, 7))
            .unwrap()
            .map(|row| row.remote_int),
        Some(70)
    );
    store
        .write_tx(|tx| {
            tx.put_entity(1, 7, b"row")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.entity_bytes(1, 7))
            .unwrap()
            .as_deref(),
        Some(&b"row"[..])
    );
}

#[test]
fn ready_waiting_and_failed_plans_use_partial_indexes() {
    let path = scratch("outbox-plan");
    let store = migrated(&path);
    assert_plan(&store, OUTBOX_READY_SQL, "outbox_ready");
    assert_plan(&store, OUTBOX_WAITING_SQL, "outbox_waiting_remote");
    assert_plan(&store, OUTBOX_FAILED_SQL, "outbox_failed");
}

fn assert_plan(store: &NativeStore, sql: &str, index: &str) {
    let plan = explain(store, sql);
    assert!(plan.contains("SEARCH"), "{plan}");
    assert!(plan.contains(index), "{plan}");
    assert!(!plan.contains("SCAN"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}
