use std::path::Path;

use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{OutboxEntryMeta, OutboxWorker};
use yomi_storage::{
    BlobPort, EvictionClass, ID_MIGRATIONS, IdRow, OUTBOX_FAILED_SQL, OUTBOX_READY_SQL,
    OUTBOX_WAITING_SQL, OutboxInsert, RemoteShape, SCHEMA_VERSION, StorageError, StoragePort,
};

use super::store::NativeStore;
use super::tests_blob::{RecHook, meta, scratch};
use super::tests_quiesce::any_locks_held;
use super::tests_tx::explain;

const EPOCH_MS: u64 = 1_798_500_000_000;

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
    let kept = meta(3, 16, EvictionClass::Avatar, 5);
    {
        let mut hook = RecHook::new();
        store
            .blobs(&mut hook)
            .unwrap()
            .put_stream_handle(kept)
            .unwrap();
    }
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
    let mut hook = RecHook::new();
    assert_eq!(
        store.blobs(&mut hook).unwrap().stat(kept.id).unwrap(),
        Some(kept)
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
    let mut store = migrated(&path);
    fill_outbox(&mut store, 12_000);
    let ready = explain(&store, OUTBOX_READY_SQL);
    assert!(
        ready.contains("USING COVERING INDEX outbox_ready"),
        "{ready}"
    );
    assert!(!ready.contains("SCAN outbox\n"), "{ready}");
    assert!(!ready.contains("SCAN TABLE outbox"), "{ready}");
    assert!(!ready.contains("TEMP B-TREE"), "{ready}");
    assert_plan(&store, OUTBOX_WAITING_SQL, "outbox_waiting_remote");
    assert_plan(&store, OUTBOX_FAILED_SQL, "outbox_failed");
}

#[test]
fn epoch_enqueue_round_trips_sqlite_and_meta() {
    let path = scratch("epoch");
    let mut store = migrated(&path);
    let target = key(1, 9);
    let payload = LocalPayload::encode(1, target, &[]).unwrap();
    let seq = store
        .write_tx(|tx| {
            tx.put_entity(1, 9, b"optimistic")?;
            OutboxWorker::enqueue_in_tx(tx, target, 1, &payload, EPOCH_MS)
        })
        .unwrap();
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(row.created_at_ms, EPOCH_MS);
    let meta = OutboxEntryMeta::pending(seq, target, row.created_at_ms, 0, row.created_at_ms);
    assert_eq!(meta.created_at_ms(), EPOCH_MS);
    assert_eq!(meta.target(), target);
}

#[test]
fn oversize_payload_is_rejected() {
    let path = scratch("oversize");
    let mut store = migrated(&path);
    let too_big = vec![7u8; 1_025];
    let err = store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 1,
                op_kind: 1,
                payload: &too_big,
                now_ms: 11,
            })
        })
        .unwrap_err();
    assert_eq!(err, StorageError::Constraint);
}

#[test]
fn quiesce_after_enqueue_releases_fcntl_locks() {
    let path = scratch("outbox-quiesce");
    let mut store = migrated(&path);
    let target = key(1, 4);
    let payload = LocalPayload::encode(1, target, &[]).unwrap();
    store
        .write_tx(|tx| {
            tx.put_entity(1, 4, b"row")?;
            OutboxWorker::enqueue_in_tx(tx, target, 1, &payload, EPOCH_MS).map(|_| ())
        })
        .unwrap();
    assert!(any_locks_held(&path));
    store.quiesce(1_000).unwrap();
    assert!(!any_locks_held(&path));
}

fn fill_outbox(store: &mut NativeStore, rows: u64) {
    store
        .write_tx(|tx| {
            let mut seq = 0;
            while seq < rows {
                tx.insert_outbox(&OutboxInsert {
                    target_kind: 1,
                    target_local: seq,
                    op_kind: 1,
                    payload: b"p",
                    now_ms: seq,
                })?;
                seq += 1;
            }
            Ok(())
        })
        .unwrap();
    let conn = store.connection().unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut seq = 1u64;
    while seq <= rows {
        match seq % 4 {
            1 => {
                conn.execute(
                    "UPDATE outbox SET next_retry_at_ms = created_at_ms + 1000000 WHERE seq_id = ?1",
                    [seq as i64],
                )
                .unwrap();
            }
            2 => {
                conn.execute(
                    "UPDATE outbox SET status = 2, waiting_kind = 1, waiting_local = ?2 WHERE seq_id = ?1",
                    rusqlite::params![seq as i64, seq as i64],
                )
                .unwrap();
            }
            3 => {
                conn.execute(
                    "UPDATE outbox SET status = 3 WHERE seq_id = ?1",
                    [seq as i64],
                )
                .unwrap();
            }
            _ => {}
        }
        seq += 1;
    }
    conn.execute_batch("COMMIT").unwrap();
}

fn assert_plan(store: &NativeStore, sql: &str, index: &str) {
    let plan = explain(store, sql);
    assert!(plan.contains(index), "{plan}");
    assert!(plan.contains("USING COVERING INDEX"), "{plan}");
    assert!(!plan.contains("SCAN outbox\n"), "{plan}");
    assert!(!plan.contains("SCAN TABLE outbox"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

fn key(kind: u16, local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(kind),
        local_raw: local,
    }
}
