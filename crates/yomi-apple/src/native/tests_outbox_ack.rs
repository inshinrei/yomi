use std::path::Path;

use yomi_id::{EncodeLease, EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{LeaseOutcome, OutboxWorker};
use yomi_storage::{
    ACK_MARKER_RETENTION, ID_MIGRATIONS, LEASE_ACK_SQL, OUTBOX_COMPLETE_SQL, OutboxInsert,
    SCHEMA_VERSION, SELECT_ACK_SQL, SELECT_BY_LOCAL, StoragePort,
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
    let v5_objects = schema_objects(&store);
    store.quiesce(1_000).unwrap();
    let mut store = migrated(&path);
    assert_eq!(store.read_tx(|rx| rx.outbox_count()).unwrap(), 4);
    for seq in 1..=4 {
        let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
        assert_eq!(state.status, (seq - 1) as u8);
        assert_eq!(state.target_local, seq);
    }
    let v6_objects = schema_objects(&store);
    for name in &v5_objects {
        assert!(
            v6_objects.contains(name),
            "missing {name} in {v6_objects:?}"
        );
    }
    store
        .connection()
        .unwrap()
        .execute("DELETE FROM outbox WHERE seq_id = 4", [])
        .unwrap();
    let next = store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 5,
                op_kind: 1,
                payload: b"p",
                now_ms: 15,
            })
        })
        .unwrap();
    assert_eq!(next, 5);
    let sql: String = store
        .connection()
        .unwrap()
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'outbox'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(sql.contains("AUTOINCREMENT"), "{sql}");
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
    let store = migrated(&path);
    store
        .read_tx(|rx| {
            assert_eq!(rx.ack_marker(1, 9)?.as_deref(), Some("ok"));
            Ok(())
        })
        .unwrap();
}

#[test]
fn completed_seq_id_is_not_reused_and_old_lease_is_stale() {
    let path = scratch("seq-reuse");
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
    assert_eq!(seq, 1);
    let mut worker = OutboxWorker::with_defaults();
    let first = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 11, true)?.unwrap().2))
        .unwrap();
    assert_eq!(first, 1);
    let second = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 40_000, true)?.unwrap().2))
        .unwrap();
    assert_eq!(second, 2);
    let applied = store
        .write_tx(|tx| worker.complete_ack(tx, seq, second, None))
        .unwrap();
    assert_eq!(applied, yomi_outbox::LeaseOutcome::Applied);
    let next = store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 8,
                op_kind: 1,
                payload: payload.as_bytes(),
                now_ms: 40_001,
            })
        })
        .unwrap();
    assert_eq!(next, 2);
    let claimed = store
        .write_tx(|tx| worker.claim_next(tx, 40_001, true))
        .unwrap()
        .unwrap();
    assert_eq!(claimed.0.seq_id(), 2);
    assert_eq!(claimed.2, 1);
    let stale_ack = store
        .write_tx(|tx| worker.complete_ack(tx, seq, first, Some("late")))
        .unwrap();
    assert_eq!(stale_ack, yomi_outbox::LeaseOutcome::Stale);
    let stale_fail = store
        .write_tx(|tx| worker.record_failure(tx, seq, first, true, true, None, 40_001, 0))
        .unwrap();
    assert_eq!(stale_fail, yomi_outbox::LeaseOutcome::Stale);
    let stale_park = store
        .write_tx(|tx| {
            worker.park_waiting_remote(
                tx,
                seq,
                first,
                EntityKey {
                    kind: EntityKind(1),
                    local_raw: 7,
                },
            )
        })
        .unwrap();
    assert_eq!(stale_park, yomi_outbox::LeaseOutcome::Stale);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let encoded = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 40_001, |body| {
        body.encode_claimed::<yomi_id::IntAckCodec>(seq, first, &())
    })
    .unwrap();
    assert_eq!(encoded, EncodeLease::Stale);
    let live = store.read_tx(|rx| rx.outbox_state(next)).unwrap().unwrap();
    assert_eq!(live.lease_gen, 1);
    assert_eq!(live.status, 1);
    assert_eq!(live.target_local, 8);
}

#[test]
fn seq_id_stays_monotonic_across_restart() {
    let path = scratch("seq-restart");
    let mut store = migrated(&path);
    let first = store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 9,
                op_kind: 1,
                payload: b"p",
                now_ms: 11,
            })
        })
        .unwrap();
    assert_eq!(first, 1);
    let mut worker = OutboxWorker::with_defaults();
    let applied = store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.complete_ack(tx, first, claimed.2, None)
        })
        .unwrap();
    assert_eq!(applied, LeaseOutcome::Applied);
    store.quiesce(1_000).unwrap();
    let mut store = migrated(&path);
    let second = store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 8,
                op_kind: 1,
                payload: b"p",
                now_ms: 12,
            })
        })
        .unwrap();
    assert_eq!(second, 2);
}

#[test]
fn binding_may_leave_a_marker_and_a_bound_put_is_skipped() {
    let path = scratch("bound-marker");
    let mut store = migrated(&path);
    store.write_tx(|tx| tx.put_ack_marker(1, 9, "pre")).unwrap();
    store.write_tx(|tx| tx.insert_id(&int_id(9))).unwrap();
    assert_eq!(marker(&store, 9).as_deref(), Some("pre"));
    store
        .write_tx(|tx| tx.put_ack_marker(1, 9, "after"))
        .unwrap();
    assert_eq!(marker(&store, 9).as_deref(), Some("pre"));
}

#[test]
fn eviction_reclaims_bound_markers_before_live_ones() {
    let path = scratch("bound-reclaim");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            let mut n = 1u64;
            while n < ACK_MARKER_RETENTION {
                tx.put_ack_marker(1, n, "m")?;
                n += 1;
            }
            tx.put_ack_marker(1, 2_000, "bound")?;
            tx.insert_id(&int_id(2_000))?;
            Ok(())
        })
        .unwrap();
    assert_eq!(marker(&store, 2_000).as_deref(), Some("bound"));
    store
        .write_tx(|tx| tx.put_ack_marker(1, 2_001, "next"))
        .unwrap();
    assert!(marker(&store, 2_000).is_none());
    assert_eq!(marker(&store, 1).as_deref(), Some("m"));
    assert_eq!(marker(&store, 2_001).as_deref(), Some("next"));
}

#[test]
fn marker_cap_evicts_oldest_unpinned_and_keeps_pinned() {
    let path = scratch("marker-cap");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            tx.put_ack_marker(1, 1, "pin")?;
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: 1,
                op_kind: 1,
                payload: b"p",
                now_ms: 11,
            })?;
            let mut n = 2u64;
            while n <= ACK_MARKER_RETENTION + 1 {
                tx.put_ack_marker(1, n, "m")?;
                n += 1;
            }
            Ok(())
        })
        .unwrap();
    let count: i64 = store
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM ack_marker", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, ACK_MARKER_RETENTION as i64);
    assert_eq!(
        store.read_tx(|rx| rx.ack_marker(1, 1)).unwrap().as_deref(),
        Some("pin")
    );
    assert!(store.read_tx(|rx| rx.ack_marker(1, 2)).unwrap().is_none());
    store
        .write_tx(|tx| {
            let mut n = 1u64;
            while n <= ACK_MARKER_RETENTION + 1 {
                tx.insert_outbox(&OutboxInsert {
                    target_kind: 1,
                    target_local: 10_000 + n,
                    op_kind: 1,
                    payload: b"p",
                    now_ms: 20,
                })?;
                tx.put_ack_marker(1, 10_000 + n, "p")?;
                n += 1;
            }
            Ok(())
        })
        .unwrap();
    let pinned: i64 = store
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM ack_marker", [], |row| row.get(0))
        .unwrap();
    assert!(pinned > ACK_MARKER_RETENTION as i64);
}

#[test]
fn collapse_deletes_the_dropped_local_marker() {
    let path = scratch("collapse-drop");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            tx.put_ack_marker(1, 4, "drop")?;
            tx.insert_alias(1, 4, 8)?;
            tx.rewrite_outbox_local(1, 4, 8)?;
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.ack_marker(1, 4)).unwrap().is_none());
    assert!(store.read_tx(|rx| rx.ack_marker(1, 8)).unwrap().is_none());
}

fn fill_markers(store: &mut NativeStore, rows: u64) {
    store
        .write_tx(|tx| {
            let mut n = 1u64;
            while n <= rows {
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
            let mut marker = 1u64;
            while marker <= ACK_MARKER_RETENTION {
                tx.put_ack_marker(1, rows + marker, "m")?;
                marker += 1;
            }
            Ok(())
        })
        .unwrap();
}

fn schema_objects(store: &NativeStore) -> Vec<String> {
    let conn = store.connection().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE tbl_name = 'outbox' AND type IN ('index', 'trigger')
             ORDER BY name",
        )
        .unwrap();
    let mut rows = stmt.query([]).unwrap();
    let mut names = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        names.push(row.get(0).unwrap());
    }
    names
}

fn marker(store: &NativeStore, local: u64) -> Option<String> {
    store.read_tx(|rx| rx.ack_marker(1, local)).unwrap()
}

fn int_id(local: u64) -> yomi_storage::IdRow {
    yomi_storage::IdRow {
        kind: 1,
        local,
        shape: yomi_storage::RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: 70,
        remote_text: String::new(),
    }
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
