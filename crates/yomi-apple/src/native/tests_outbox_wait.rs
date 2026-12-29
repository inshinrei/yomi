use std::path::Path;

use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_storage::{
    ID_MIGRATIONS, IdRow, OUTBOX_WAKE_SQL, OutboxInsert, RETARGET_ALIAS_SQL, RemoteShape,
    SCHEMA_VERSION, StoragePort,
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
fn v4_outbox_statuses_survive_the_alias_migration() {
    let path = scratch("v4-status");
    let mut store = NativeStore::open(&path, 4).unwrap();
    store.run_migrations(4, &ID_MIGRATIONS[..4]).unwrap();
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
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(1))
            .unwrap()
            .unwrap()
            .status,
        0
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(2))
            .unwrap()
            .unwrap()
            .status,
        1
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(3))
            .unwrap()
            .unwrap()
            .status,
        2
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(4))
            .unwrap()
            .unwrap()
            .status,
        3
    );
}

#[test]
fn retarget_alias_searches_the_winner_index() {
    let path = scratch("alias-plan");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            let mut dropped = 1u64;
            while dropped <= 2_000 {
                tx.insert_alias(1, dropped, dropped + 10_000)?;
                dropped += 1;
            }
            Ok(())
        })
        .unwrap();
    let plan = explain(&store, RETARGET_ALIAS_SQL);
    assert!(plan.contains("SEARCH"), "{plan}");
    assert!(plan.contains("id_alias_winner"), "{plan}");
    assert!(!plan.contains("SCAN id_alias"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

#[test]
fn alias_ord_plans_use_the_ord_index() {
    let path = scratch("ord-plan");
    let store = migrated(&path);
    let listed = explain(&store, yomi_storage::LIST_ALIAS_SQL);
    assert!(listed.contains("id_alias_ord"), "{listed}");
    let prune = explain(&store, yomi_storage::PRUNE_ALIAS_SQL);
    assert!(
        prune.contains("SEARCH id_alias USING PRIMARY KEY"),
        "{prune}"
    );
    assert!(!prune.contains("SCAN id_alias\n"), "{prune}");
    let pins = explain(&store, yomi_storage::PIN_OUTBOX_SQL);
    assert!(!pins.contains("TEMP B-TREE"), "{pins}");
}

#[test]
fn scoped_children_search_the_parent_index() {
    let path = scratch("parent-plan");
    let store = migrated(&path);
    let kids = explain(&store, yomi_storage::SCOPED_CHILDREN_SQL);
    assert!(kids.contains("SEARCH"), "{kids}");
    assert!(kids.contains("id_map_parent"), "{kids}");
    assert!(!kids.contains("SCAN id_map"), "{kids}");
}

#[test]
fn alias_rejects_dropped_equal_to_winner() {
    let path = scratch("alias-self");
    let mut store = migrated(&path);
    let err = store.write_tx(|tx| tx.insert_alias(1, 4, 4));
    assert!(err.is_err());
}

#[test]
fn alias_retention_keeps_a_parked_dropped_key() {
    let path = scratch("alias-retain");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let dropped = edge.mint_local::<()>(yomi_id::EntityKind(1));
    let winner = edge.mint_local::<()>(yomi_id::EntityKind(1));
    let payload = LocalPayload::encode(1, key(1, dropped.raw()), &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(1, dropped.raw()), 1, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.park_waiting_remote(tx, seq, claimed.2, key(1, dropped.raw()))?;
            Ok(())
        })
        .unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.bind_ack::<yomi_id::IntAckCodec>(
            yomi_id::EntityKind(1),
            winner,
            &5i64.to_le_bytes(),
            |id, _| id,
        )?;
        body.bind_ack::<yomi_id::IntAckCodec>(
            yomi_id::EntityKind(1),
            dropped,
            &5i64.to_le_bytes(),
            |_, holder| holder,
        )?;
        Ok(())
    })
    .unwrap();
    for n in 0..1_100u64 {
        let optimistic = edge.mint_local::<()>(yomi_id::EntityKind(3));
        let holder = edge.mint_local::<()>(yomi_id::EntityKind(3));
        yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 13, |body| {
            body.bind_ack::<yomi_id::IntAckCodec>(
                yomi_id::EntityKind(3),
                holder,
                &(10_000 + n as i64).to_le_bytes(),
                |id, _| id,
            )?;
            body.bind_ack::<yomi_id::IntAckCodec>(
                yomi_id::EntityKind(3),
                optimistic,
                &(10_000 + n as i64).to_le_bytes(),
                |_, holder| holder,
            )?;
            Ok(())
        })
        .unwrap();
    }
    let count = store.write_tx(|tx| tx.alias_count()).unwrap();
    assert!(count <= yomi_storage::ALIAS_RETENTION, "{count}");
    let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert_eq!(state.status, 0);
    assert_eq!(state.waiting_local, None);
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(row.target_local, dropped.raw());
    assert_eq!(
        yomi_id::LocalId::<()>::from_raw(row.target_local).to_req_id(),
        dropped.raw().to_string()
    );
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
                payload: payload_bytes().as_slice(),
                now_ms: 11,
            })
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.park_waiting_remote(tx, seq, claimed.2, key(1, 9))?;
            tx.insert_id(&int_row(1, 9, 90))?;
            worker.on_remote_bound(tx, key(1, 9), 12)?;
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
                    payload: payload_bytes().as_slice(),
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

fn payload_bytes() -> Vec<u8> {
    LocalPayload::encode(1, key(1, 1), &[])
        .unwrap()
        .as_bytes()
        .to_vec()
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
