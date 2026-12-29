#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{LeaseOutcome, OutboxConfig, OutboxWorker};
use yomi_prim::Counter;
use yomi_storage::{ID_MIGRATIONS, OutboxInsert, SCHEMA_VERSION, StoragePort};

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(1),
        local_raw: local,
    }
}

fn enqueue(store: &mut NativeStore, local: u64, now_ms: u64) -> u64 {
    let payload = LocalPayload::encode(1, key(local), &[]).unwrap();
    store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(local), 1, &payload, now_ms))
        .unwrap()
}

fn enqueue_raw(store: &mut NativeStore, local: u64, now_ms: u64) -> u64 {
    store
        .write_tx(|tx| {
            tx.insert_outbox(&OutboxInsert {
                target_kind: 1,
                target_local: local,
                op_kind: 1,
                payload: b"p",
                now_ms,
            })
        })
        .unwrap()
}

fn claim(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    now_ms: u64,
    online: bool,
) -> Option<(u64, u64)> {
    store
        .write_tx(|tx| {
            Ok(worker
                .claim_next(tx, now_ms, online)?
                .map(|(meta, _, lease_gen)| (meta.seq_id(), lease_gen)))
        })
        .unwrap()
}

#[allow(clippy::too_many_arguments)]
fn fail(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    seq: u64,
    lease_gen: u64,
    retryable: bool,
    online: bool,
    retry_after: Option<u64>,
    now_ms: u64,
    jitter: u64,
) -> LeaseOutcome {
    store
        .write_tx(|tx| {
            worker.record_failure(
                tx,
                seq,
                lease_gen,
                retryable,
                online,
                retry_after,
                now_ms,
                jitter,
            )
        })
        .unwrap()
}

#[test]
fn sqlite_offline_period_burns_zero_attempts() {
    let path = scratch("offline");
    let mut store = open_migrated(&path);
    let seq = enqueue(&mut store, 1, 10);
    let mut worker = OutboxWorker::with_defaults();
    assert!(claim(&mut store, &mut worker, 10, false).is_none());
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(seq))
            .unwrap()
            .unwrap()
            .attempts,
        0
    );
    let (claimed, lease_gen) = claim(&mut store, &mut worker, 10, true).unwrap();
    assert_eq!(claimed, seq);
    fail(
        &mut store,
        &mut worker,
        seq,
        lease_gen,
        true,
        false,
        None,
        20,
        0,
    );
    let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert_eq!(state.attempts, 0);
    assert_eq!(state.status, 0);
}

#[test]
fn sqlite_crashed_lease_recovers_exactly_at_thirty_seconds() {
    let path = scratch("lease");
    let mut store = open_migrated(&path);
    let seq = enqueue(&mut store, 1, 1_000);
    let mut worker = OutboxWorker::with_defaults();
    assert_eq!(
        claim(&mut store, &mut worker, 1_000, true).map(|row| row.0),
        Some(seq)
    );
    store.crash_close().unwrap();
    let mut store = open_migrated(&path);
    let mut recovered = OutboxWorker::with_defaults();
    assert!(claim(&mut store, &mut recovered, 30_999, true).is_none());
    assert_eq!(
        claim(&mut store, &mut recovered, 31_000, true).map(|row| row.0),
        Some(seq)
    );
}

#[test]
fn sqlite_crash_before_commit_during_claim_leaves_pending() {
    let path = scratch("claim-crash");
    let mut store = open_migrated(&path);
    let seq = enqueue(&mut store, 1, 10);
    store
        .crash_before_commit(|tx| {
            let mut worker = OutboxWorker::with_defaults();
            worker.claim_next(tx, 10, true)?;
            Ok(())
        })
        .unwrap();
    let store = open_migrated(&path);
    let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert_eq!(state.status, 0);
    assert!(state.claimable);
    assert_eq!(state.lease_gen, 0);
}

#[test]
fn sqlite_stale_failure_does_not_overwrite_a_newer_lease() {
    let path = scratch("stale");
    let mut store = open_migrated(&path);
    let seq = enqueue(&mut store, 1, 0);
    let mut first = OutboxWorker::with_defaults();
    let (_, lease_gen1) = claim(&mut store, &mut first, 0, true).unwrap();
    let mut second = OutboxWorker::with_defaults();
    let (_, lease_gen2) = claim(&mut store, &mut second, 30_000, true).unwrap();
    assert_ne!(lease_gen1, lease_gen2);
    assert_eq!(
        fail(
            &mut store, &mut first, seq, lease_gen1, true, true, None, 30_000, 0
        ),
        LeaseOutcome::Stale
    );
    let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert_eq!(state.status, 1);
    assert_eq!(state.attempts, 0);
    assert_eq!(state.lease_gen, lease_gen2);
}

#[test]
fn sqlite_backoff_retry_after_and_attempt_budget() {
    let path = scratch("backoff");
    let mut store = open_migrated(&path);
    let seq = enqueue(&mut store, 1, 0);
    let mut worker = OutboxWorker::with_defaults();
    let (_, lease_gen) = claim(&mut store, &mut worker, 0, true).unwrap();
    fail(
        &mut store,
        &mut worker,
        seq,
        lease_gen,
        true,
        true,
        None,
        0,
        0,
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(seq))
            .unwrap()
            .unwrap()
            .next_retry_at_ms,
        1_000
    );
    assert!(claim(&mut store, &mut worker, 999, true).is_none());
    let (_, lease_gen) = claim(&mut store, &mut worker, 1_000, true).unwrap();
    fail(
        &mut store,
        &mut worker,
        seq,
        lease_gen,
        true,
        true,
        Some(5_000),
        1_000,
        0,
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(seq))
            .unwrap()
            .unwrap()
            .next_retry_at_ms,
        6_000
    );
}

#[test]
fn sqlite_permanent_and_fifth_online_failure_dead_letter() {
    let path = scratch("dead");
    let mut store = open_migrated(&path);
    let perm = enqueue(&mut store, 1, 0);
    let mut worker = OutboxWorker::with_defaults();
    let (_, lease_gen) = claim(&mut store, &mut worker, 0, true).unwrap();
    fail(
        &mut store,
        &mut worker,
        perm,
        lease_gen,
        false,
        true,
        None,
        0,
        0,
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(perm))
            .unwrap()
            .unwrap()
            .status,
        3
    );

    let seq = enqueue(&mut store, 2, 1);
    let mut now = 1u64;
    for _ in 0..5 {
        let (_, lease_gen) = claim(&mut store, &mut worker, now, true).unwrap();
        fail(
            &mut store,
            &mut worker,
            seq,
            lease_gen,
            true,
            true,
            None,
            now,
            0,
        );
        now = store
            .read_tx(|rx| rx.outbox_state(seq))
            .unwrap()
            .unwrap()
            .next_retry_at_ms
            .max(now);
    }
    let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert_eq!(state.attempts, 5);
    assert_eq!(state.status, 3);
}

#[test]
fn sqlite_dead_letter_never_exceeds_two_hundred() {
    let path = scratch("prune");
    let mut store = open_migrated(&path);
    let mut worker = OutboxWorker::with_defaults();
    let mut seq = 0;
    while seq < 201 {
        let id = enqueue_raw(&mut store, seq, seq);
        let (_, lease_gen) = claim(&mut store, &mut worker, seq, true).unwrap();
        fail(
            &mut store,
            &mut worker,
            id,
            lease_gen,
            false,
            true,
            None,
            seq,
            0,
        );
        seq += 1;
    }
    assert_eq!(failed_count(&store, 201), 200);
    assert_eq!(worker.count(Counter::DeadLetterPruned), 1);
    let age = OutboxConfig::DEFAULT.dead_letter_max_age_ms;
    store
        .write_tx(|tx| worker.prune_dead_letter(tx, age + 1))
        .unwrap();
    assert_eq!(failed_count(&store, 201), 199);
}

#[test]
fn sqlite_starvation_sequence_still_claims_the_older_due_row() {
    let path = scratch("starve");
    let mut store = open_migrated(&path);
    let mut worker = OutboxWorker::with_defaults();
    let mut n = 0;
    while n < 111 {
        enqueue_raw(&mut store, n, n);
        n += 1;
    }
    let mut seq = 1;
    while seq <= 40 {
        let (id, lease_gen) = claim(&mut store, &mut worker, 111, true).unwrap();
        assert_eq!(id, seq);
        fail(
            &mut store,
            &mut worker,
            id,
            lease_gen,
            true,
            true,
            Some(1_000_000),
            111,
            0,
        );
        seq += 1;
    }
    let (older, older_gen) = claim(&mut store, &mut worker, 111, true).unwrap();
    assert_eq!(older, 41);
    fail(
        &mut store,
        &mut worker,
        older,
        older_gen,
        true,
        true,
        Some(50),
        111,
        0,
    );
    let mut newer = 42;
    while newer <= 111 {
        let (id, lease_gen) = claim(&mut store, &mut worker, 111, true).unwrap();
        assert_eq!(id, newer);
        fail(
            &mut store,
            &mut worker,
            id,
            lease_gen,
            true,
            true,
            Some(1),
            111,
            0,
        );
        newer += 1;
    }
    let mut now = 1_200;
    let mut saw_older = false;
    for _ in 0..200 {
        let Some((id, lease_gen)) = claim(&mut store, &mut worker, now, true) else {
            break;
        };
        if id == 41 {
            saw_older = true;
            break;
        }
        fail(
            &mut store,
            &mut worker,
            id,
            lease_gen,
            true,
            true,
            Some(1),
            now,
            0,
        );
        now += 1_000;
    }
    assert!(saw_older);
}

#[test]
fn sqlite_claim_order_is_created_at_then_seq() {
    let path = scratch("order");
    let mut store = open_migrated(&path);
    let first = enqueue_raw(&mut store, 1, 50);
    let second = enqueue_raw(&mut store, 2, 40);
    let third = enqueue_raw(&mut store, 3, 40);
    let mut worker = OutboxWorker::with_defaults();
    assert_eq!(
        claim(&mut store, &mut worker, 50, true).map(|row| row.0),
        Some(second)
    );
    assert_eq!(
        claim(&mut store, &mut worker, 50, true).map(|row| row.0),
        Some(third)
    );
    assert_eq!(
        claim(&mut store, &mut worker, 50, true).map(|row| row.0),
        Some(first)
    );
}

#[test]
fn sqlite_backed_off_prefix_does_not_hide_later_ready_row() {
    let path = scratch("prefix");
    let mut store = open_migrated(&path);
    let mut worker = OutboxWorker::with_defaults();
    let mut n = 0;
    while n < 50 {
        let seq = enqueue_raw(&mut store, n, n);
        let (_, lease_gen) = claim(&mut store, &mut worker, 49, true).unwrap();
        fail(
            &mut store,
            &mut worker,
            seq,
            lease_gen,
            true,
            true,
            Some(1_000_000),
            49,
            0,
        );
        n += 1;
    }
    let ready = enqueue_raw(&mut store, 99, 99);
    assert_eq!(
        claim(&mut store, &mut worker, 99, true).map(|row| row.0),
        Some(ready)
    );
}

#[test]
fn sqlite_clock_going_backwards_demotes_not_due_rows() {
    let path = scratch("clock");
    let mut store = open_migrated(&path);
    let seq = enqueue_raw(&mut store, 1, 100);
    let mut worker = OutboxWorker::with_defaults();
    assert!(claim(&mut store, &mut worker, 50, true).is_none());
    let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert!(!state.claimable);
}

fn failed_count(store: &NativeStore, last_seq: u64) -> u64 {
    store
        .read_tx(|rx| {
            let mut seq = 1;
            let mut failed = 0;
            while seq <= last_seq {
                if rx.outbox_state(seq)?.is_some_and(|state| state.status == 3) {
                    failed += 1;
                }
                seq += 1;
            }
            Ok(failed)
        })
        .unwrap()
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
    path.push(format!("yomi-f018-{tag}-{}", std::process::id()));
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
