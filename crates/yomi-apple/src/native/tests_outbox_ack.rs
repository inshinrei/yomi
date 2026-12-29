use std::path::Path;

use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_storage::{
    ID_MIGRATIONS, LEASE_ACK_SQL, OUTBOX_COMPLETE_SQL, OutboxInsert, SCHEMA_VERSION,
    SELECT_ACK_SQL, SELECT_BY_LOCAL, StoragePort,
};

use super::store::NativeStore;
use super::tests_quiesce::any_locks_held;
use super::tests_tx::explain;

#[test]
fn v5_outbox_statuses_survive_the_ack_marker_migration() {
    let path = scratch("v5-status");
    let mut store = NativeStore::open(&path, 5).unwrap();
    store.run_migrations(5, &ID_MIGRATIONS[..5]).unwrap();
    {
        let conn = store.connection().unwrap();
        conn.execute_batch(
            "INSERT INTO outbox (
                target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
                created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status, claimable,
                lease_gen, failed_at_ms
            ) VALUES
                (1, 1, NULL, NULL, 1, x'01010100', 11, 0, 11, 0, 0, 1, 0, 0),
                (1, 2, NULL, NULL, 1, x'01010200', 12, 50, 12, 0, 1, 0, 1, 0),
                (1, 3, 1, 9, 1, x'01010300', 13, 0, 13, 0, 2, 0, 1, 0),
                (1, 4, NULL, NULL, 1, x'01010400', 14, 0, 14, 5, 3, 0, 1, 14);",
        )
        .unwrap();
    }
    store.quiesce(1_000).unwrap();
    let store = migrated(&path);
    assert_eq!(store.read_tx(|rx| rx.outbox_count()).unwrap(), 4);
    for seq in 1..=4 {
        let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
        assert_eq!(state.status, (seq - 1) as u8);
        assert_eq!(state.target_local, seq);
    }
}

#[test]
fn ack_and_id_lookups_search_primary_keys_at_12k_rows() {
    let path = scratch("ack-plan");
    let mut store = migrated(&path);
    fill_markers(&mut store, 12_000);
    let ack = explain(&store, SELECT_ACK_SQL);
    assert!(ack.contains("SEARCH"), "{ack}");
    assert!(
        ack.contains("PRIMARY KEY") || ack.contains("ack_marker"),
        "{ack}"
    );
    assert!(!ack.contains("SCAN ack_marker"), "{ack}");
    assert!(!ack.contains("SCAN TABLE ack_marker"), "{ack}");
    let id = explain(&store, SELECT_BY_LOCAL);
    assert!(id.contains("SEARCH"), "{id}");
    assert!(!id.contains("SCAN id_map"), "{id}");
    assert!(!id.contains("SCAN TABLE id_map"), "{id}");
    let done = explain(&store, OUTBOX_COMPLETE_SQL);
    assert!(done.contains("SEARCH"), "{done}");
    assert!(!done.contains("SCAN outbox\n"), "{done}");
    assert!(!done.contains("SCAN TABLE outbox"), "{done}");
    let lease = explain(&store, LEASE_ACK_SQL);
    assert!(lease.contains("SEARCH"), "{lease}");
    assert!(!lease.contains("SCAN outbox"), "{lease}");
    assert!(!lease.contains("SCAN id_map"), "{lease}");
    assert!(!lease.contains("SCAN ack_marker"), "{lease}");
    assert!(!lease.contains("SCAN id_alias"), "{lease}");
}

#[test]
fn quiesce_after_complete_ack_releases_fcntl_locks() {
    let path = scratch("ack-quiesce");
    let mut store = migrated(&path);
    let payload = LocalPayload::encode(
        1,
        EntityKey {
            kind: EntityKind(1),
            local_raw: 9,
        },
        &[],
    )
    .unwrap();
    let seq = store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 9,
                op_kind: 1,
                payload: payload.as_bytes(),
                now_ms: 11,
            })
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.complete_ack(tx, seq, claimed.2, Some("ok"))?;
            Ok(())
        })
        .unwrap();
    assert!(any_locks_held(&path));
    store.quiesce(1_000).unwrap();
    assert!(!any_locks_held(&path));
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            assert_eq!(tx.ack_marker(1, 9)?.as_deref(), Some("ok"));
            Ok(())
        })
        .unwrap();
}

fn fill_markers(store: &mut NativeStore, rows: u64) {
    store
        .write_tx(|tx| {
            let mut n = 1u64;
            while n <= rows {
                tx.put_ack_marker(1, n, "m")?;
                tx.insert_id(&yomi_storage::IdRow {
                    kind: 1,
                    local: n,
                    shape: yomi_storage::RemoteShape::Int64,
                    parent_kind: 0,
                    parent_local: 0,
                    remote_int: n as i64,
                    remote_text: String::new(),
                })?;
                tx.insert_outbox(&OutboxInsert {
                    target_kind: 1,
                    target_local: n,
                    op_kind: 1,
                    payload: b"p",
                    now_ms: n,
                })?;
                n += 1;
            }
            Ok(())
        })
        .unwrap();
}

fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> std::path::PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f020-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}
