#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{LeaseOutcome, OutboxWorker};
use yomi_storage::StorageTx;
use yomi_storage::{ID_MIGRATIONS, IdRow, RemoteShape, SCHEMA_VERSION, StoragePort};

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

fn enqueue_raw(store: &mut NativeStore, local: u64, now_ms: u64) -> u64 {
    store
        .write_tx(|tx| {
            let payload = LocalPayload::encode(1, key(1, local), &[key(1, 9)]).unwrap();
            OutboxWorker::enqueue_in_tx(tx, key(1, local), 1, &payload, now_ms)
        })
        .unwrap()
}

fn claim(store: &mut NativeStore, worker: &mut OutboxWorker, now_ms: u64) -> (u64, u64) {
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, now_ms, true)?.unwrap();
            Ok((claimed.0.seq_id(), claimed.2))
        })
        .unwrap()
}

struct CrashStore<'a> {
    store: &'a mut NativeStore,
}

impl StoragePort for CrashStore<'_> {
    fn durability_mode(&self) -> yomi_storage::DurabilityMode {
        self.store.durability_mode()
    }

    fn run_migrations(
        &mut self,
        current: u32,
        steps: &[yomi_storage::Migration],
    ) -> Result<(), yomi_storage::StorageError> {
        self.store.run_migrations(current, steps)
    }

    fn write_tx<R>(
        &mut self,
        body: impl FnOnce(&mut dyn StorageTx) -> Result<R, yomi_storage::StorageError>,
    ) -> Result<R, yomi_storage::StorageError> {
        self.store.crash_before_commit(body)?;
        Err(yomi_storage::StorageError::Io)
    }

    fn read_tx<R>(
        &self,
        body: impl FnOnce(&dyn yomi_storage::StoreRead) -> Result<R, yomi_storage::StorageError>,
    ) -> Result<R, yomi_storage::StorageError> {
        self.store.read_tx(body)
    }

    fn quiesce(&mut self, deadline_ms: u64) -> Result<(), yomi_storage::StorageError> {
        self.store.quiesce(deadline_ms)
    }
}

fn persist_and_wake(
    worker: &mut OutboxWorker,
    store: &mut NativeStore,
    row: &IdRow,
    now_ms: u64,
) -> Result<(), yomi_storage::StorageError> {
    let mut edge = yomi_outbox::open_edge(store)?;
    yomi_outbox::edge_commit(store, worker, &mut edge, now_ms, |body| {
        body.bind_ack::<yomi_id::IntAckCodec>(
            EntityKind(row.kind),
            yomi_id::LocalId::<()>::from_raw(row.local),
            &row.remote_int.to_le_bytes(),
            |id, _| id,
        )?;
        Ok(())
    })?;
    let _ = edge.take_woke();
    Ok(())
}

fn persist_collapse(
    worker: &mut OutboxWorker,
    store: &mut NativeStore,
    winner: &IdRow,
    dropped: EntityKey,
    now_ms: u64,
) -> Result<usize, yomi_storage::StorageError> {
    let mut edge = yomi_outbox::open_edge(store)?;
    yomi_outbox::edge_commit(store, worker, &mut edge, now_ms, |body| {
        body.bind_ack::<yomi_id::IntAckCodec>(
            EntityKind(winner.kind),
            yomi_id::LocalId::<()>::from_raw(winner.local),
            &winner.remote_int.to_le_bytes(),
            |id, _| id,
        )?;
        body.bind_ack::<yomi_id::IntAckCodec>(
            dropped.kind,
            yomi_id::LocalId::<()>::from_raw(dropped.local_raw),
            &winner.remote_int.to_le_bytes(),
            |_, holder| holder,
        )?;
        Ok(())
    })?;
    Ok(edge.take_woke())
}

fn state(store: &NativeStore, seq: u64) -> yomi_storage::OutboxState {
    store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap()
}

#[test]
fn sqlite_create_chat_then_message_parks_until_bind() {
    let path = scratch("accept");
    let mut store = open_migrated(&path);
    let chat = 9u64;
    let create = store
        .write_tx(|tx| {
            let payload = LocalPayload::encode(1, key(1, chat), &[]).unwrap();
            OutboxWorker::enqueue_in_tx(tx, key(1, chat), 1, &payload, 10)
        })
        .unwrap();
    let send = store
        .write_tx(|tx| {
            let payload = LocalPayload::encode(2, key(2, 3), &[key(1, chat)]).unwrap();
            OutboxWorker::enqueue_in_tx(tx, key(2, 3), 2, &payload, 11)
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let (create_seq, _create_gen) = claim(&mut store, &mut worker, 11);
    assert_eq!(create_seq, create);
    let (send_seq, send_gen) = claim(&mut store, &mut worker, 11);
    assert_eq!(send_seq, send);
    store
        .write_tx(|tx| {
            worker.park_waiting_remote(tx, send, send_gen, key(1, chat))?;
            Ok(())
        })
        .unwrap();
    let parked = state(&store, send);
    assert_eq!(parked.status, 2);
    assert_eq!(parked.attempts, 0);
    assert_eq!(parked.waiting_kind, Some(1));
    assert_eq!(parked.waiting_local, Some(chat));
    assert!(!parked.claimable);
    persist_and_wake(&mut worker, &mut store, &int_row(1, chat, 70), 12).unwrap();
    let woken = state(&store, send);
    assert_eq!(woken.status, 0);
    assert!(woken.claimable);
    assert_eq!(woken.waiting_kind, None);
    assert_eq!(woken.attempts, 0);
    let (again, _) = claim(&mut store, &mut worker, 12);
    assert_eq!(again, send);
    assert_eq!(state(&store, send).attempts, 0);
}

#[test]
fn sqlite_lost_wakeup_requeues_when_dep_is_already_bound() {
    let path = scratch("lost");
    let mut store = open_migrated(&path);
    let seq = enqueue_raw(&mut store, 1, 10);
    let mut worker = OutboxWorker::with_defaults();
    let (_, lease_gen) = claim(&mut store, &mut worker, 10);
    store
        .write_tx(|tx| tx.insert_id(&int_row(1, 9, 90)))
        .unwrap();
    let outcome = store
        .write_tx(|tx| worker.park_waiting_remote(tx, seq, lease_gen, key(1, 9)))
        .unwrap();
    assert_eq!(outcome, LeaseOutcome::Applied);
    let row = state(&store, seq);
    assert_eq!(row.status, 0);
    assert!(row.claimable);
    assert_eq!(row.attempts, 0);
}

#[test]
fn sqlite_stale_park_changes_zero_rows() {
    let path = scratch("stale");
    let mut store = open_migrated(&path);
    let seq = enqueue_raw(&mut store, 1, 0);
    let mut first = OutboxWorker::with_defaults();
    let (_, lease_gen1) = claim(&mut store, &mut first, 0);
    let mut second = OutboxWorker::with_defaults();
    let (_, lease_gen2) = claim(&mut store, &mut second, 30_000);
    let outcome = store
        .write_tx(|tx| first.park_waiting_remote(tx, seq, lease_gen1, key(1, 9)))
        .unwrap();
    assert_eq!(outcome, LeaseOutcome::Stale);
    let row = state(&store, seq);
    assert_eq!(row.status, 1);
    assert_eq!(row.lease_gen, lease_gen2);
}

#[test]
fn sqlite_collapse_wakes_dropped_and_winner_waiters() {
    let path = scratch("collapse");
    let mut store = open_migrated(&path);
    let dropped = enqueue_raw(&mut store, 1, 10);
    let winner_wait = enqueue_raw(&mut store, 2, 11);
    let mut worker = OutboxWorker::with_defaults();
    let (_, dropped_gen) = claim(&mut store, &mut worker, 11);
    store
        .write_tx(|tx| {
            worker.park_waiting_remote(tx, dropped, dropped_gen, key(1, 4))?;
            Ok(())
        })
        .unwrap();
    let (_, winner_gen) = claim(&mut store, &mut worker, 11);
    store
        .write_tx(|tx| {
            worker.park_waiting_remote(tx, winner_wait, winner_gen, key(1, 5))?;
            Ok(())
        })
        .unwrap();
    let woke =
        persist_collapse(&mut worker, &mut store, &int_row(1, 5, 40), key(1, 4), 12).unwrap();
    assert_eq!(woke, 2);
    assert_eq!(state(&store, dropped).status, 0);
    assert_eq!(state(&store, winner_wait).status, 0);
}

#[test]
fn sqlite_crash_before_commit_keeps_bind_and_wake_together() {
    let path = scratch("crash-bind");
    let mut store = open_migrated(&path);
    let seq = enqueue_raw(&mut store, 1, 10);
    let mut worker = OutboxWorker::with_defaults();
    let (_, lease_gen) = claim(&mut store, &mut worker, 10);
    store
        .write_tx(|tx| {
            worker.park_waiting_remote(tx, seq, lease_gen, key(1, 9))?;
            Ok(())
        })
        .unwrap();
    let mut crash = CrashStore { store: &mut store };
    let mut edge = yomi_outbox::open_edge(&crash).unwrap();
    let err = yomi_outbox::edge_commit(&mut crash, &mut worker, &mut edge, 11, |body| {
        body.bind_ack::<yomi_id::IntAckCodec>(
            yomi_id::EntityKind(1),
            yomi_id::LocalId::<()>::from_raw(9),
            &90i64.to_le_bytes(),
            |id, _| id,
        )?;
        Ok(())
    });
    assert!(err.is_err());
    drop(store);
    let store = open_migrated(&path);
    assert!(store.read_tx(|rx| rx.id_by_local(1, 9)).unwrap().is_none());
    let row = state(&store, seq);
    assert_eq!(row.status, 2);
    assert_eq!(row.waiting_local, Some(9));
}

#[test]
fn sqlite_committed_bind_wakes_the_parked_row() {
    let path = scratch("crash-commit");
    let mut store = open_migrated(&path);
    let seq = enqueue_raw(&mut store, 1, 10);
    let mut worker = OutboxWorker::with_defaults();
    let (_, lease_gen) = claim(&mut store, &mut worker, 10);
    store
        .write_tx(|tx| {
            worker.park_waiting_remote(tx, seq, lease_gen, key(1, 9))?;
            Ok(())
        })
        .unwrap();
    persist_and_wake(&mut worker, &mut store, &int_row(1, 9, 90), 11).unwrap();
    store.crash_close().unwrap();
    let store = open_migrated(&path);
    assert!(store.read_tx(|rx| rx.id_by_local(1, 9)).unwrap().is_some());
    assert_eq!(state(&store, seq).status, 0);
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
    path.push(format!("yomi-f019-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(sidecar(&path, "-wal"));
    let _ = std::fs::remove_file(sidecar(&path, "-shm"));
    let _ = std::fs::remove_file(sidecar(&path, "-journal"));
    path
}

fn sidecar(path: &Path, tail: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(tail);
    PathBuf::from(raw)
}
