#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{EncodeLease, EntityKey, EntityKind, LocalId, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_storage::{ID_MIGRATIONS, IdRow, RemoteShape, SCHEMA_VERSION, StoragePort};

const CHAT: EntityKind = EntityKind(1);

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: CHAT,
        local_raw: local,
    }
}

fn payload(local: u64) -> LocalPayload {
    LocalPayload::encode(1, key(local), &[]).unwrap()
}

fn int_row(local: u64, remote: i64) -> IdRow {
    IdRow {
        kind: 1,
        local,
        shape: RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: remote,
        remote_text: String::new(),
    }
}

fn send(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    seq: u64,
    local: u64,
    now_ms: u64,
) -> EncodeLease<()> {
    let mut edge = yomi_outbox::open_edge(store).unwrap();
    yomi_outbox::edge_commit(store, worker, &mut edge, now_ms, |cx| {
        let claimed = cx
            .with_worker(|worker, tx| worker.claim_next(tx, now_ms, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        if claimed.0.seq_id() != seq {
            return Err(yomi_id::PersistError::Constraint);
        }
        assert_eq!(
            claimed.0.req_local().to_req_id(),
            LocalId::<()>::from_raw(local).to_req_id()
        );
        cx.encode_claimed::<yomi_id::IntAckCodec>(seq, claimed.2, &())
    })
    .unwrap()
}

#[test]
fn sqlite_crash_after_200_issues_zero_duplicate_posts_across_100_seeds() {
    for seed in 0..100 {
        let path = scratch(&format!("ack-{seed}"));
        let mut store = open_migrated(&path);
        let local = 9 + (seed % 5);
        let seq = store
            .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(local), 1, &payload(local), 11))
            .unwrap();
        let mut worker = OutboxWorker::with_defaults();
        let first = send(&mut store, &mut worker, seq, local, 11);
        assert_eq!(first, EncodeLease::Ready(()), "seed {seed}");
        store
            .write_tx(|tx| {
                if seed % 3 != 1 {
                    tx.insert_id(&int_row(local, 80 + seed as i64))?;
                }
                if seed % 3 != 0 {
                    tx.put_ack_marker(1, local, "ok")?;
                }
                Ok(())
            })
            .unwrap();
        store.crash_close().unwrap();
        let mut store = open_migrated(&path);
        let mut worker = OutboxWorker::with_defaults();
        let again = send(&mut store, &mut worker, seq, local, 50_000);
        assert_eq!(again, EncodeLease::Acked, "seed {seed}");
        assert!(
            store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_none(),
            "seed {seed}"
        );
    }
}

#[test]
fn sqlite_crash_before_ack_resends_the_same_req_id() {
    let path = scratch("before-ack");
    let mut store = open_migrated(&path);
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 1, &payload(9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let first = send(&mut store, &mut worker, seq, 9, 11);
    assert_eq!(first, EncodeLease::Ready(()));
    store.crash_close().unwrap();
    let mut store = open_migrated(&path);
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(
        LocalId::<()>::from_raw(row.target_local).to_req_id(),
        LocalId::<()>::from_raw(9).to_req_id()
    );
    let mut worker = OutboxWorker::with_defaults();
    let second = send(&mut store, &mut worker, seq, 9, 50_000);
    assert_eq!(second, EncodeLease::Ready(()));
}

#[test]
fn sqlite_crash_before_commit_leaves_bind_and_complete_unapplied() {
    let path = scratch("crash-commit");
    let mut store = open_migrated(&path);
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 1, &payload(9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 11, true)?.unwrap().2))
        .unwrap();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let crashed = store.crash_before_commit(|tx| {
        tx.insert_id(&int_row(9, 70))?;
        tx.put_ack_marker(1, 9, "ok")?;
        worker.complete_ack(tx, seq, lease_gen, Some("ok"))?;
        Ok(())
    });
    assert!(crashed.is_ok());
    let _ = edge.take_woke();
    let mut store = open_migrated(&path);
    assert!(store.read_tx(|rx| rx.id_by_local(1, 9)).unwrap().is_none());
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_some());
    store
        .write_tx(|tx| {
            assert!(tx.ack_marker(1, 9)?.is_none());
            Ok(())
        })
        .unwrap();
}

fn open_migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f020-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}
