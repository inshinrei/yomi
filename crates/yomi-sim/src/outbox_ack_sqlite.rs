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
    posts: Vec<String>,
}

fn send(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    server: &mut Server,
    seq: u64,
    now_ms: u64,
) -> EncodeLease<String> {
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
    if let EncodeLease::Ready(req) = &encoded {
        server.posts.push(req.clone());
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
        let req = local.to_req_id().as_str().to_string();
        let op = if seed % 7 == 0 { 2 } else { 1 };
        let seq = store
            .write_tx(|tx| {
                OutboxWorker::enqueue_in_tx(tx, key(local.raw()), op, &payload(op, local.raw()), 11)
            })
            .unwrap();
        let mut worker = OutboxWorker::with_defaults();
        let mut server = Server { posts: Vec::new() };
        let first = send(&mut store, &mut worker, &mut server, seq, 11);
        assert_eq!(first, EncodeLease::Ready(req.clone()), "seed {seed}");
        if seed % 3 == 0 {
            store.crash_close().unwrap();
            store = open_migrated(&path);
            worker = OutboxWorker::with_defaults();
            let retry = send(&mut store, &mut worker, &mut server, seq, 50_000);
            assert_eq!(retry, EncodeLease::Ready(req.clone()), "seed {seed}");
            assert_eq!(server.posts, vec![req.clone(), req.clone()], "seed {seed}");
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
            let outcome =
                yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
                    body.complete_ack(seq, lease_gen, Some("ok"))
                })
                .unwrap();
            assert_eq!(outcome, LeaseOutcome::Applied, "seed {seed}");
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
            let remote = if seed % 2 == 0 {
                80 + seed as i64
            } else {
                180 + seed as i64
            };
            let winner = edge.mint_local::<()>(CHAT);
            yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 14, |body| {
                body.bind_ack::<yomi_id::IntAckCodec>(
                    CHAT,
                    winner,
                    &remote.to_le_bytes(),
                    |id, _| id,
                )?;
                body.bind_ack::<yomi_id::IntAckCodec>(
                    CHAT,
                    local,
                    &remote.to_le_bytes(),
                    |_, holder| holder,
                )?;
                Ok(())
            })
            .unwrap();
            let alias = store
                .write_tx(|tx| tx.alias_winner(CHAT.0, local.raw()))
                .unwrap();
            assert_eq!(alias, Some(winner.raw()), "seed {seed}");
        }
        store.crash_close().unwrap();
        let mut store = open_migrated(&path);
        let mut worker = OutboxWorker::with_defaults();
        let before = server.posts.len();
        let watch_op = store
            .read_tx(|rx| rx.outbox_row(watch))
            .unwrap()
            .map(|row| row.op_kind)
            .unwrap();
        let again = send(&mut store, &mut worker, &mut server, watch, 90_000);
        if watch_op == 1 {
            assert_eq!(again, EncodeLease::Acked, "seed {seed}");
            assert_eq!(server.posts.len(), before, "seed {seed}");
        } else {
            assert_eq!(again, EncodeLease::Ready(req.clone()), "seed {seed}");
            assert_eq!(server.posts.len(), before + 1, "seed {seed}");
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
    let mut server = Server { posts: Vec::new() };
    let req = LocalId::<()>::from_raw(9).to_req_id().as_str().to_string();
    assert_eq!(
        send(&mut store, &mut worker, &mut server, seq, 11),
        EncodeLease::Ready(req.clone())
    );
    store.crash_close().unwrap();
    let mut store = open_migrated(&path);
    let mut worker = OutboxWorker::with_defaults();
    assert_eq!(
        send(&mut store, &mut worker, &mut server, seq, 50_000),
        EncodeLease::Ready(req.clone())
    );
    assert_eq!(server.posts, vec![req.clone(), req]);
    wipe(&path);
}

#[test]
fn sqlite_crash_before_commit_leaves_complete_unapplied() {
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
        let outcome = worker.complete_ack(tx, seq, lease_gen, Some("ok"))?;
        assert_eq!(outcome, LeaseOutcome::Applied);
        Ok(())
    });
    assert!(crashed.is_ok());
    let store = open_migrated(&path);
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_some());
    store
        .read_tx(|rx| {
            assert!(rx.ack_marker(1, 9)?.is_none());
            Ok(())
        })
        .unwrap();
    wipe(&path);
}

#[test]
fn sqlite_collapse_drops_markers_and_alias_eviction_keeps_none() {
    let path = scratch("collapse");
    let mut store = open_migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let winner = edge.mint_local::<()>(CHAT);
    let dropped = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    let seq = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(tx, key(dropped.raw()), 1, &payload(1, dropped.raw()), 11)
        })
        .unwrap();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 11, true)?.unwrap().2))
        .unwrap();
    let applied = store
        .write_tx(|tx| worker.complete_ack(tx, seq, lease_gen, Some("drop")))
        .unwrap();
    assert_eq!(applied, LeaseOutcome::Applied);
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.bind_ack::<yomi_id::IntAckCodec>(CHAT, winner, &9i64.to_le_bytes(), |id, _| id)?;
        body.bind_ack::<yomi_id::IntAckCodec>(CHAT, dropped, &9i64.to_le_bytes(), |_, holder| {
            holder
        })?;
        Ok(())
    })
    .unwrap();
    store
        .read_tx(|rx| {
            assert!(rx.ack_marker(1, winner.raw())?.is_none());
            assert!(rx.ack_marker(1, dropped.raw())?.is_none());
            Ok(())
        })
        .unwrap();
    store
        .write_tx(|tx| {
            for n in 0..1_030u64 {
                tx.insert_alias(1, 1_000 + n, winner.raw())?;
            }
            tx.evict_alias()?;
            assert!(tx.alias_winner(1, dropped.raw())?.is_none());
            Ok(())
        })
        .unwrap();
    assert!(
        store
            .read_tx(|rx| rx.ack_marker(1, winner.raw()))
            .unwrap()
            .is_none()
    );

    let later = edge.mint_local::<()>(CHAT);
    let holder = edge.mint_local::<()>(CHAT);
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 13, |body| {
        body.bind_ack::<yomi_id::IntAckCodec>(CHAT, holder, &11i64.to_le_bytes(), |id, _| id)?;
        body.bind_ack::<yomi_id::IntAckCodec>(CHAT, later, &11i64.to_le_bytes(), |_, held| held)?;
        Ok(())
    })
    .unwrap();
    let seq = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(tx, key(later.raw()), 1, &payload(1, later.raw()), 14)
        })
        .unwrap();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 14, true)?.unwrap().2))
        .unwrap();
    let applied = store
        .write_tx(|tx| worker.complete_ack(tx, seq, lease_gen, Some("late")))
        .unwrap();
    assert_eq!(applied, LeaseOutcome::Applied);
    store
        .read_tx(|rx| {
            assert!(rx.ack_marker(1, holder.raw())?.is_none());
            assert!(rx.ack_marker(1, later.raw())?.is_none());
            Ok(())
        })
        .unwrap();
    wipe(&path);
}

#[test]
fn sqlite_non_create_stale_marker_and_missing_park() {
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
    let mut server = Server { posts: Vec::new() };
    assert_eq!(
        send(&mut store, &mut worker, &mut server, seq, 11),
        EncodeLease::Ready(local.to_req_id().as_str().to_string())
    );

    let unbound = edge.mint_local::<()>(CHAT);
    let create = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(tx, key(unbound.raw()), 1, &payload(1, unbound.raw()), 12)
        })
        .unwrap();
    let claimed = store
        .write_tx(|tx| worker.claim_next(tx, 12, true))
        .unwrap()
        .unwrap();
    assert_eq!(claimed.0.seq_id(), create);
    let lease_gen = claimed.2;
    let stale = store
        .write_tx(|tx| worker.complete_ack(tx, create, lease_gen + 1, Some("ok")))
        .unwrap();
    assert_eq!(stale, LeaseOutcome::Stale);
    assert!(
        store
            .read_tx(|rx| rx.ack_marker(1, unbound.raw()))
            .unwrap()
            .is_none()
    );
    let applied = store
        .write_tx(|tx| worker.complete_ack(tx, create, lease_gen, Some("etag")))
        .unwrap();
    assert_eq!(applied, LeaseOutcome::Applied);
    assert_eq!(
        store
            .read_tx(|rx| rx.ack_marker(1, unbound.raw()))
            .unwrap()
            .as_deref(),
        Some("etag")
    );
    let missing = store
        .write_tx(|tx| worker.complete_ack(tx, create, lease_gen, None))
        .unwrap();
    assert_eq!(missing, LeaseOutcome::Stale);
    let fail = store
        .write_tx(|tx| worker.record_failure(tx, create, lease_gen, true, true, None, 12, 0))
        .unwrap();
    assert_eq!(fail, LeaseOutcome::Stale);
    let park = store
        .write_tx(|tx| worker.park_waiting_remote(tx, create, lease_gen, key(unbound.raw())))
        .unwrap();
    assert_eq!(park, LeaseOutcome::Stale);
    wipe(&path);
}

#[test]
fn sqlite_swallowed_ack_errors_abort_the_commit() {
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
        let swallowed = body.complete_ack(seq, lease_gen, Some(&too_long));
        assert!(swallowed.is_err());
        Ok(())
    });
    assert!(err.is_err());
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_some());

    store
        .write_tx(|tx| {
            tx.insert_alias(1, 9, 8)?;
            tx.insert_alias(1, 8, 7)?;
            Ok(())
        })
        .unwrap();
    let err = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 13, |body| {
        let swallowed = body.encode_claimed::<yomi_id::IntAckCodec>(seq, lease_gen, &());
        assert!(swallowed.is_err());
        Ok(())
    });
    assert!(err.is_err());
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_some());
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
