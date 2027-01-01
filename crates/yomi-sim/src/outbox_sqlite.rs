#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

use yomi_outbox::OutboxWorker;
use yomi_storage::StorageTx;

use crate::outbox_crash::{CRASH_POINTS, CommitCrash, payload, target};

fn write_pair(tx: &mut dyn StorageTx, now_ms: u64) -> Result<u64, yomi_storage::StorageError> {
    tx.put_entity(
        target().kind.0,
        target().local_raw,
        b"optimistic",
        yomi_storage::EntityParentWrite::Keep,
        yomi_storage::EntityRankWrite::Keep,
    )?;
    let payload = payload().map_err(|_| yomi_storage::StorageError::Constraint)?;
    OutboxWorker::enqueue_in_tx(tx, target(), 1, &payload, now_ms)
}

fn write_until(
    tx: &mut dyn StorageTx,
    crash: CommitCrash,
    now_ms: u64,
) -> Result<(), yomi_storage::StorageError> {
    match crash {
        CommitCrash::BeforeBegin | CommitCrash::AfterCommit => Ok(()),
        CommitCrash::AfterDomain => {
            tx.put_entity(
                target().kind.0,
                target().local_raw,
                b"optimistic",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Keep,
            )?;
            Ok(())
        }
        CommitCrash::AfterOutbox | CommitCrash::BeforeCommit => {
            write_pair(tx, now_ms)?;
            Ok(())
        }
    }
}

#[test]
fn sqlite_crash_at_every_commit_boundary_is_atomic() {
    for crash in CRASH_POINTS {
        let first = run_sqlite(crash, "a");
        let second = run_sqlite(crash, "b");
        assert_eq!(first, second, "{crash:?}");
        assert!(first.both_or_neither(), "{crash:?} {first:?}");
        match crash {
            CommitCrash::AfterCommit => {
                assert!(first.entity, "{crash:?}");
                assert!(first.outbox, "{crash:?}");
            }
            _ => {
                assert!(!first.entity, "{crash:?}");
                assert!(!first.outbox, "{crash:?}");
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    entity: bool,
    outbox: bool,
}

impl Seen {
    fn both_or_neither(self) -> bool {
        self.entity == self.outbox
    }
}

fn run_sqlite(crash: CommitCrash, tag: &str) -> Seen {
    let path = scratch(crash, tag);
    let mut store = open_migrated(&path);
    match crash {
        CommitCrash::BeforeBegin => {
            store.crash_close().unwrap();
        }
        CommitCrash::AfterCommit => {
            store.write_tx(|tx| write_pair(tx, 11).map(|_| ())).unwrap();
            store.crash_close().unwrap();
        }
        other => {
            store
                .crash_before_commit(|tx| write_until(tx, other, 11))
                .unwrap();
        }
    }
    drop(store);
    let store = open_migrated(&path);
    store
        .read_tx(|rx| {
            Ok(Seen {
                entity: rx
                    .entity_bytes(target().kind.0, target().local_raw)?
                    .is_some(),
                outbox: rx.outbox_count()? > 0,
            })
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
fn scratch(crash: CommitCrash, tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f017-{crash:?}-{tag}-{}", std::process::id()));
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

#[test]
fn committed_payload_round_trips_local_ids() {
    let path = scratch(CommitCrash::AfterCommit, "payload");
    let mut store = open_migrated(&path);
    let now = 1_798_500_000_000;
    let seq = store.write_tx(|tx| write_pair(tx, now)).unwrap();
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(row.payload, payload().unwrap().as_bytes());
    assert_eq!(row.created_at_ms, now);
    let meta = yomi_outbox::OutboxEntryMeta::pending(seq, target(), now, 0, now);
    assert_eq!(meta.created_at_ms(), now);
    let (op, key, keys) = yomi_id::LocalPayload::decode(&row.payload).unwrap();
    assert_eq!(op, 1);
    assert_eq!(key, target());
    assert!(keys.is_empty());
}
