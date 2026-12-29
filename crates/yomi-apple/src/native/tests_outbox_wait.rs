use std::path::Path;

use yomi_id::{EntityKey, EntityKind};
use yomi_outbox::{OutboxWorker, bind_remote};
use yomi_storage::{
    ID_MIGRATIONS, IdRow, OUTBOX_WAKE_SQL, OutboxInsert, RemoteShape, SCHEMA_VERSION, StoragePort,
};

use super::store::NativeStore;
use super::tests_quiesce::any_locks_held;
use super::tests_tx::explain;

#[test]
fn wake_update_searches_waiting_remote_index() {
    let path = scratch("wake-plan");
    let mut store = migrated(&path);
    fill_mixed(&mut store, 12_000);
    let plan = explain(&store, OUTBOX_WAKE_SQL);
    assert!(plan.contains("SEARCH"), "{plan}");
    assert!(plan.contains("outbox_waiting_remote"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    assert!(!plan.contains("SCAN outbox\n"), "{plan}");
    assert!(!plan.contains("SCAN TABLE outbox"), "{plan}");
}

#[test]
fn quiesce_after_park_and_wake_releases_fcntl_locks() {
    let path = scratch("wait-quiesce");
    let mut store = migrated(&path);
    let seq = store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 1,
                op_kind: 1,
                payload: b"p",
                now_ms: 11,
            })
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.park_waiting_remote(tx, seq, claimed.2, key(1, 9), 11)?;
            bind_remote(&mut worker, tx, &int_row(1, 9, 90), 12)?;
            Ok(())
        })
        .unwrap();
    assert!(any_locks_held(&path));
    store.quiesce(1_000).unwrap();
    assert!(!any_locks_held(&path));
}

fn fill_mixed(store: &mut NativeStore, rows: u64) {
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
                    rusqlite::params![seq as i64, (seq % 50) as i64],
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

fn int_row(kind: u16, local: u64, remote: i64) -> IdRow {
    IdRow {
        kind,
        local,
        shape: RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: remote,
        remote_text: String::new(),
    }
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> std::path::PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f019-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}
