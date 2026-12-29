#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{EncodeLease, EntityKey, EntityKind, LocalId, LocalPayload};
use yomi_outbox::{LeaseOutcome, OutboxWorker};
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

const CHAT: EntityKind = EntityKind(1);

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: CHAT,
        local_raw: local,
    }
}

fn payload(op: u16, local: u64) -> LocalPayload {
    LocalPayload::encode(op, key(local), &[]).unwrap()
}

struct Server {
    posts: u32,
}

fn send(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    server: &mut Server,
    seq: u64,
    now_ms: u64,
) -> EncodeLease<()> {
    let mut edge = yomi_outbox::open_edge(store).unwrap();
    let encoded = yomi_outbox::edge_commit(store, worker, &mut edge, now_ms, |cx| {
        let claimed = cx
            .with_worker(|worker, tx| worker.claim_next(tx, now_ms, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        if claimed.0.seq_id() != seq {
            return Err(yomi_id::PersistError::Constraint);
        }
        cx.encode_claimed::<yomi_id::IntAckCodec>(seq, claimed.2, &())
    })
    .unwrap();
    if matches!(encoded, EncodeLease::Ready(())) {
        server.posts = server.posts.saturating_add(1);
    }
    encoded
}

#[test]
fn sqlite_crash_after_200_issues_zero_duplicate_posts_across_100_seeds() {
    for seed in 0..100u64 {
        let path = scratch(&format!("ack-{seed}"));
        let mut store = open_migrated(&path);
        let mut edge = yomi_outbox::open_edge(&store).unwrap();
        let local = edge.mint_local::<()>(CHAT);
        let op = if seed % 7 == 0 { 2 } else { 1 };
        let seq = store
            .write_tx(|tx| {
                OutboxWorker::enqueue_in_tx(tx, key(local.raw()), op, &payload(op, local.raw()), 11)
            })
            .unwrap();
        let mut worker = OutboxWorker::with_defaults();
        let mut server = Server { posts: 0 };
        let first = send(&mut store, &mut worker, &mut server, seq, 11);
        assert_eq!(first, EncodeLease::Ready(()), "seed {seed}");
        assert_eq!(server.posts, 1, "seed {seed}");
        if seed % 3 == 0 {
            store.crash_close().unwrap();
            store = open_migrated(&path);
            worker = OutboxWorker::with_defaults();
            let retry = send(&mut store, &mut worker, &mut server, seq, 50_000);
            assert_eq!(retry, EncodeLease::Ready(()), "seed {seed}");
            assert_eq!(server.posts, 2, "seed {seed}");
        }
        if seed % 2 == 0 {
            yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
                body.bind_ack::<yomi_id::IntAckCodec>(
                    CHAT,
                    local,
                    &(80 + seed as i64).to_le_bytes(),
                    |id, _| id,
                )?;
                Ok(())
            })
            .unwrap();
        } else {
            let lease_gen = store
                .read_tx(|rx| rx.outbox_state(seq))
                .unwrap()
                .unwrap()
                .lease_gen;
            yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
                body.complete_ack(seq, lease_gen, Some("ok"))?;
                Ok(())
            })
            .unwrap();
        }
        let watch = if seed % 2 == 0 {
            seq
        } else {
            store
                .write_tx(|tx| {
                    OutboxWorker::enqueue_in_tx(
                        tx,
                        key(local.raw()),
                        1,
                        &payload(1, local.raw()),
                        13,
                    )
                })
                .unwrap()
        };
        if seed % 5 == 0 {
            let winner = edge.mint_local::<()>(CHAT);
            yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 14, |body| {
                body.bind_ack::<yomi_id::IntAckCodec>(
                    CHAT,
                    winner,
                    &(80 + seed as i64).to_le_bytes(),
                    |_, holder| holder,
                )?;
                Ok(())
            })
            .unwrap();
        }
        store.crash_close().unwrap();
        let mut store = open_migrated(&path);
        let mut worker = OutboxWorker::with_defaults();
        let before = server.posts;
        let watch_op = store
            .read_tx(|rx| rx.outbox_row(watch))
            .unwrap()
            .map(|row| row.op_kind)
            .unwrap_or(1);
        let again = send(&mut store, &mut worker, &mut server, watch, 90_000);
        if watch_op == 1 {
            assert_eq!(again, EncodeLease::Acked, "seed {seed}");
            assert_eq!(server.posts, before, "seed {seed}");
        } else {
            assert_eq!(again, EncodeLease::Ready(()), "seed {seed}");
            assert_eq!(server.posts, before + 1, "seed {seed}");
        }
        wipe(&path);
    }
}

#[test]
fn sqlite_crash_before_ack_resends_the_same_req_id() {
    let path = scratch("before-ack");
    let mut store = open_migrated(&path);
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 1, &payload(1, 9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let mut server = Server { posts: 0 };
    assert_eq!(
        send(&mut store, &mut worker, &mut server, seq, 11),
        EncodeLease::Ready(())
    );
    store.crash_close().unwrap();
    let mut store = open_migrated(&path);
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(
        LocalId::<()>::from_raw(row.target_local).to_req_id(),
        LocalId::<()>::from_raw(9).to_req_id()
    );
    let mut worker = OutboxWorker::with_defaults();
    assert_eq!(
        send(&mut store, &mut worker, &mut server, seq, 50_000),
        EncodeLease::Ready(())
    );
    assert_eq!(server.posts, 2);
    wipe(&path);
}

#[test]
fn sqlite_crash_before_commit_leaves_bind_and_complete_unapplied() {
    let path = scratch("crash-commit");
    let mut store = open_migrated(&path);
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 1, &payload(1, 9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 11, true)?.unwrap().2))
        .unwrap();
    let crashed = store.crash_before_commit(|tx| {
        worker.complete_ack(tx, seq, lease_gen, Some("ok"))?;
        Ok(())
    });
    assert!(crashed.is_ok());
    let mut store = open_migrated(&path);
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_some());
    store
        .write_tx(|tx| {
            assert!(tx.ack_marker(1, 9)?.is_none());
            Ok(())
        })
        .unwrap();
    wipe(&path);
}

#[test]
fn sqlite_non_create_stale_marker_and_alias() {
    let path = scratch("cases");
    let mut store = open_migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let local = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 10, |body| {
        body.bind_ack::<yomi_id::IntAckCodec>(CHAT, local, &70i64.to_le_bytes(), |id, _| id)?;
        Ok(())
    })
    .unwrap();
    let seq = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(tx, key(local.raw()), 2, &payload(2, local.raw()), 11)
        })
        .unwrap();
    let mut server = Server { posts: 0 };
    assert_eq!(
        send(&mut store, &mut worker, &mut server, seq, 11),
        EncodeLease::Ready(())
    );
    assert_eq!(server.posts, 1);

    let create = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(tx, key(local.raw()), 1, &payload(1, local.raw()), 12)
        })
        .unwrap();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 12, true)?.unwrap().2))
        .unwrap();
    let stale = store
        .write_tx(|tx| worker.complete_ack(tx, create, lease_gen + 1, Some("ok")))
        .unwrap();
    assert_eq!(stale, LeaseOutcome::Stale);
    store
        .write_tx(|tx| {
            worker.complete_ack(tx, create, lease_gen, Some("etag"))?;
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.outbox_row(create)).unwrap().is_none());
    store
        .write_tx(|tx| {
            assert_eq!(tx.ack_marker(1, local.raw())?.as_deref(), Some("etag"));
            Ok(())
        })
        .unwrap();
    let missing = store
        .write_tx(|tx| worker.complete_ack(tx, create, lease_gen, None))
        .unwrap();
    assert_eq!(missing, LeaseOutcome::Stale);
    let fail = store
        .write_tx(|tx| worker.record_failure(tx, create, lease_gen, true, true, None, 12, 0))
        .unwrap();
    assert_eq!(fail, LeaseOutcome::Stale);

    let dropped = edge.mint_local::<()>(CHAT);
    let parked = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(tx, key(dropped.raw()), 1, &payload(1, dropped.raw()), 13)
        })
        .unwrap();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 13, true)?.unwrap();
            worker.complete_ack(tx, claimed.0.seq_id(), claimed.2, Some("drop"))?;
            Ok(())
        })
        .unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 14, |body| {
        body.bind_ack::<yomi_id::IntAckCodec>(CHAT, local, &70i64.to_le_bytes(), |id, _| id)?;
        body.bind_ack::<yomi_id::IntAckCodec>(CHAT, dropped, &70i64.to_le_bytes(), |_, holder| {
            holder
        })?;
        Ok(())
    })
    .unwrap();
    store
        .write_tx(|tx| {
            assert_eq!(tx.ack_marker(1, local.raw())?.as_deref(), Some("etag"));
            assert!(tx.ack_marker(1, dropped.raw())?.is_none());
            Ok(())
        })
        .unwrap();
    let _ = parked;
    wipe(&path);
}

#[test]
fn sqlite_swallowed_complete_ack_error_aborts_the_commit() {
    let path = scratch("latch");
    let mut store = open_migrated(&path);
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 1, &payload(1, 9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 11, true)?.unwrap().2))
        .unwrap();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let err = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        let too_long = "x".repeat(65);
        let _ = body.complete_ack(seq, lease_gen, Some(&too_long));
        Ok(())
    });
    assert!(err.is_err());
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_some());
    store
        .write_tx(|tx| {
            assert!(tx.ack_marker(1, 9)?.is_none());
            Ok(())
        })
        .unwrap();
    wipe(&path);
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
    wipe(&path);
    path
}

#[allow(clippy::disallowed_methods)]
fn wipe(path: &Path) {
    let _ = std::fs::remove_file(path);
    for tail in ["-wal", "-shm", "-journal"] {
        let mut raw = path.as_os_str().to_os_string();
        raw.push(tail);
        let _ = std::fs::remove_file(PathBuf::from(raw));
    }
}
