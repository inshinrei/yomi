use std::path::Path;

use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{OutboxEntryMeta, OutboxWorker};
use yomi_storage::{
    BlobPort, EvictionClass, ID_MIGRATIONS, IdRow, OUTBOX_CLAIM_HEAD_SQL, OUTBOX_DEMOTE_PLAN_SQL,
    OUTBOX_DEMOTE_SQL, OUTBOX_DUE_LEASE_PLAN_SQL, OUTBOX_DUE_RETRY_PLAN_SQL, OUTBOX_DUE_SAMPLE_SQL,
    OUTBOX_EXPIRED_SAMPLE_SQL, OUTBOX_FAILED_SQL, OUTBOX_LEASE_SQL, OUTBOX_LEASED_HEAD_PLAN_SQL,
    OUTBOX_LEASED_WALK_SQL, OUTBOX_PROMOTE_SQL, OUTBOX_READY_SQL, OUTBOX_RECOVER_SQL,
    OUTBOX_UNREADY_HEAD_PLAN_SQL, OUTBOX_UNREADY_WALK_SQL, OUTBOX_WAITING_SQL, OutboxInsert,
    RemoteShape, SCHEMA_VERSION, StorageError, StoragePort,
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
fn v3_outbox_rows_survive_the_claim_migration() {
    let path = scratch("v3-claim");
    let mut store = NativeStore::open(&path, 3).unwrap();
    store.run_migrations(3, &ID_MIGRATIONS[..3]).unwrap();
    {
        let conn = store.connection().unwrap();
        conn.execute_batch(
            "INSERT INTO outbox (
                target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
                created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status
            ) VALUES (1, 7, NULL, NULL, 1, x'70', 11, 0, 11, 0, 0);
            INSERT INTO outbox (
                target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
                created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status
            ) VALUES (1, 8, NULL, NULL, 1, x'70', 12, 0, 1012, 1, 0);
            INSERT INTO outbox (
                target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
                created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status
            ) VALUES (1, 9, NULL, NULL, 1, x'70', 13, 50, 13, 0, 1);
            INSERT INTO outbox (
                target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
                created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status
            ) VALUES (1, 10, 1, 7, 1, x'70', 14, 0, 14, 0, 2);
            INSERT INTO outbox (
                target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
                created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status
            ) VALUES (1, 11, NULL, NULL, 1, x'70', 15, 0, 15, 5, 3);",
        )
        .unwrap();
    }
    store.quiesce(1_000).unwrap();
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    assert_eq!(store.read_tx(|rx| rx.outbox_count()).unwrap(), 5);
    let ready = store.read_tx(|rx| rx.outbox_state(1)).unwrap().unwrap();
    assert_eq!(ready.status, 0);
    assert!(ready.claimable);
    let delayed = store.read_tx(|rx| rx.outbox_state(2)).unwrap().unwrap();
    assert_eq!(delayed.next_retry_at_ms, 1012);
    assert!(!delayed.claimable);
    let leased = store.read_tx(|rx| rx.outbox_state(3)).unwrap().unwrap();
    assert_eq!(leased.status, 1);
    assert!(!leased.claimable);
    let waiting = store.read_tx(|rx| rx.outbox_state(4)).unwrap().unwrap();
    assert_eq!(waiting.status, 2);
    assert!(!waiting.claimable);
    let failed = store.read_tx(|rx| rx.outbox_state(5)).unwrap().unwrap();
    assert_eq!(failed.status, 3);
    assert!(!failed.claimable);
    assert_eq!(failed.failed_at_ms, 15);
}

#[test]
fn claimable_requires_pending_status() {
    let path = scratch("claimable-status");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 1,
                op_kind: 1,
                payload: b"p",
                now_ms: 11,
            })?;
            Ok(())
        })
        .unwrap();
    let conn = store.connection().unwrap();
    let err = conn
        .execute(
            "UPDATE outbox SET status = 3, claimable = 1 WHERE seq_id = 1",
            [],
        )
        .unwrap_err();
    assert!(matches!(err, rusqlite::Error::SqliteFailure(_, _)));
    let err = conn
        .execute(
            "UPDATE outbox SET status = 2, claimable = 1, waiting_kind = 1, waiting_local = 1 WHERE seq_id = 1",
            [],
        )
        .unwrap_err();
    assert!(matches!(err, rusqlite::Error::SqliteFailure(_, _)));
}

#[test]
fn ready_waiting_and_failed_plans_use_partial_indexes() {
    let path = scratch("outbox-plan");
    let mut store = migrated(&path);
    fill_outbox(&mut store, 12_000);
    let ready = explain(&store, OUTBOX_READY_SQL);
    assert!(ready.contains("SEARCH"), "{ready}");
    assert!(ready.contains("outbox_claim"), "{ready}");
    assert!(!ready.contains("SCAN outbox\n"), "{ready}");
    assert!(!ready.contains("SCAN TABLE outbox"), "{ready}");
    assert!(!ready.contains("TEMP B-TREE"), "{ready}");
    let retry = explain_plan(&store, OUTBOX_DUE_RETRY_PLAN_SQL);
    assert!(retry.contains("SEARCH"), "{retry}");
    assert!(retry.contains("outbox_due_retry"), "{retry}");
    assert!(!retry.contains("TEMP B-TREE"), "{retry}");
    let lease = explain_plan(&store, OUTBOX_DUE_LEASE_PLAN_SQL);
    assert!(lease.contains("SEARCH"), "{lease}");
    assert!(lease.contains("outbox_due_lease"), "{lease}");
    assert!(!lease.contains("TEMP B-TREE"), "{lease}");
    let unready = explain_plan(&store, OUTBOX_UNREADY_HEAD_PLAN_SQL);
    assert!(unready.contains("SEARCH"), "{unready}");
    assert!(unready.contains("outbox_unready"), "{unready}");
    assert!(!unready.contains("TEMP B-TREE"), "{unready}");
    let leased = explain_plan(&store, OUTBOX_LEASED_HEAD_PLAN_SQL);
    assert!(leased.contains("SEARCH"), "{leased}");
    assert!(leased.contains("outbox_leased_order"), "{leased}");
    assert!(!leased.contains("TEMP B-TREE"), "{leased}");
    let demote = explain_plan(&store, OUTBOX_DEMOTE_PLAN_SQL);
    assert!(demote.contains("SEARCH"), "{demote}");
    for sql in [
        OUTBOX_UNREADY_WALK_SQL,
        OUTBOX_DUE_SAMPLE_SQL,
        OUTBOX_LEASED_WALK_SQL,
        OUTBOX_EXPIRED_SAMPLE_SQL,
        OUTBOX_PROMOTE_SQL,
        OUTBOX_RECOVER_SQL,
        OUTBOX_LEASE_SQL,
        OUTBOX_DEMOTE_SQL,
        OUTBOX_CLAIM_HEAD_SQL,
    ] {
        let plan = explain(&store, sql);
        assert!(plan.contains("SEARCH"), "{sql}\n{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{sql}\n{plan}");
        assert!(!plan.contains("SCAN outbox\n"), "{sql}\n{plan}");
        assert!(!plan.contains("SCAN TABLE outbox"), "{sql}\n{plan}");
    }
    assert!(!demote.contains("TEMP B-TREE"), "{demote}");
    assert_plan(&store, OUTBOX_WAITING_SQL, "outbox_waiting_remote");
    assert_plan(&store, OUTBOX_FAILED_SQL, "outbox_failed_age");
}

#[test]
fn interleaved_due_rows_claim_in_created_order() {
    let path = scratch("outbox-interleave");
    let mut store = migrated(&path);
    let mut worker = OutboxWorker::with_defaults();
    let (older, newer) = store
        .write_tx(|tx| {
            let older = tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 1,
                op_kind: 1,
                payload: b"a",
                now_ms: 1,
            })?;
            let newer = tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 2,
                op_kind: 1,
                payload: b"b",
                now_ms: 2,
            })?;
            Ok((older, newer))
        })
        .unwrap();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 2, true)?.unwrap();
            assert_eq!(claimed.0.seq_id(), older);
            worker.record_failure(tx, older, claimed.2, true, true, Some(10_000), 2, 0)?;
            let claimed = worker.claim_next(tx, 2, true)?.unwrap();
            assert_eq!(claimed.0.seq_id(), newer);
            worker.record_failure(tx, newer, claimed.2, true, true, Some(100), 2, 0)?;
            Ok(())
        })
        .unwrap();
    let claimed = store
        .write_tx(|tx| worker.claim_next(tx, 2_000, true))
        .unwrap()
        .unwrap();
    assert_eq!(claimed.0.seq_id(), newer);
    let later = store
        .write_tx(|tx| worker.claim_next(tx, 20_000, true))
        .unwrap()
        .unwrap();
    assert_eq!(later.0.seq_id(), older);
}

#[test]
fn late_due_row_behind_a_long_prefix_is_claimed() {
    let path = scratch("outbox-late-due");
    let mut store = migrated(&path);
    insert_rows(&mut store, 40);
    let conn = store.connection().unwrap();
    conn.execute_batch(
        "UPDATE outbox SET claimable = 0, next_retry_at_ms = 1000000 WHERE seq_id < 40;
         UPDATE outbox SET claimable = 0, next_retry_at_ms = 10 WHERE seq_id = 40;",
    )
    .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let claimed = store
        .write_tx(|tx| worker.claim_next(tx, 10, true))
        .unwrap()
        .unwrap();
    assert_eq!(claimed.0.seq_id(), 40);
}

#[test]
fn late_expired_lease_behind_unexpired_prefix_is_claimed() {
    let path = scratch("outbox-late-lease");
    let mut store = migrated(&path);
    insert_rows(&mut store, 40);
    let conn = store.connection().unwrap();
    conn.execute_batch(
        "UPDATE outbox SET status = 1, claimable = 0, lease_until_ms = 1000000 WHERE seq_id < 40;
         UPDATE outbox SET status = 1, claimable = 0, lease_until_ms = 10 WHERE seq_id = 40;",
    )
    .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let claimed = store
        .write_tx(|tx| worker.claim_next(tx, 100, true))
        .unwrap()
        .unwrap();
    assert_eq!(claimed.0.seq_id(), 40);
}

#[test]
fn due_index_fallback_can_miss_an_older_late_retry() {
    let path = scratch("outbox-fallback-order");
    let mut store = migrated(&path);
    insert_rows(&mut store, 111);
    let conn = store.connection().unwrap();
    conn.execute_batch(
        "UPDATE outbox SET claimable = 0, next_retry_at_ms = 1000000 WHERE seq_id <= 40;
         UPDATE outbox SET claimable = 0, next_retry_at_ms = 50 WHERE seq_id = 41;
         UPDATE outbox SET claimable = 0, next_retry_at_ms = 1 WHERE seq_id >= 42;",
    )
    .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let claimed = store
        .write_tx(|tx| worker.claim_next(tx, 50, true))
        .unwrap()
        .unwrap();
    assert_eq!(claimed.0.seq_id(), 42);
    assert_ne!(claimed.0.seq_id(), 41);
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

fn insert_rows(store: &mut NativeStore, rows: u64) {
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
                    "UPDATE outbox SET next_retry_at_ms = created_at_ms + 1000000, claimable = 0 WHERE seq_id = ?1",
                    [seq as i64],
                )
                .unwrap();
            }
            2 => {
                conn.execute(
                    "UPDATE outbox SET status = 2, claimable = 0, waiting_kind = 1, waiting_local = ?2 WHERE seq_id = ?1",
                    rusqlite::params![seq as i64, seq as i64],
                )
                .unwrap();
            }
            3 => {
                conn.execute(
                    "UPDATE outbox SET status = 3, claimable = 0, failed_at_ms = created_at_ms WHERE seq_id = ?1",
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

fn explain_plan(store: &NativeStore, sql: &str) -> String {
    let conn = store.connection().unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    let count = stmt.parameter_count();
    let mut rows = stmt
        .query(rusqlite::params_from_iter(std::iter::repeat_n(0i64, count)))
        .unwrap();
    let mut text = String::new();
    while let Some(row) = rows.next().unwrap() {
        let detail: String = row.get(3).unwrap();
        text.push_str(&detail);
        text.push('\n');
    }
    text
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
