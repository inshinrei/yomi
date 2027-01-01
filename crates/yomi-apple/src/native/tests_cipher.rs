#![cfg(feature = "encryption-sqlite3mc")]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use yomi_storage::{ID_MIGRATIONS, IdRow, RemoteShape, SCHEMA_VERSION, StorageError, StoragePort};

use super::store::NativeStore;

const KEY: [u8; 32] = [
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
];
const WRONG: [u8; 32] = [0xff; 32];
const MAGIC: &[u8] = b"SQLite format 3\0";

#[test]
fn encrypted_file_hides_the_sqlite_header() {
    let path = scratch("header");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store.write_tx(|tx| tx.insert_id(&int_row(1, 42))).unwrap();
    store.quiesce(1_000).unwrap();
    let bytes = read_file(&path);
    assert!(bytes.len() >= MAGIC.len());
    assert_ne!(&bytes[..MAGIC.len()], MAGIC);
}

#[test]
fn encrypted_v3_enqueue_round_trips() {
    let path = scratch("outbox");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    let target = yomi_id::EntityKey {
        kind: yomi_id::EntityKind(1),
        local_raw: 9,
    };
    let payload = yomi_id::LocalPayload::encode(1, target, &[]).unwrap();
    let seq = store
        .write_tx(|tx| {
            tx.put_entity(
                1,
                9,
                b"optimistic",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Keep,
            )?;
            yomi_outbox::OutboxWorker::enqueue_in_tx(tx, target, 1, &payload, 1_798_500_000_000)
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.entity_bytes(1, 9))
            .unwrap()
            .as_deref(),
        Some(&b"optimistic"[..])
    );
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(row.created_at_ms, 1_798_500_000_000);
    assert_eq!(row.payload, payload.as_bytes());
}

#[test]
fn encrypted_park_and_wake_round_trip() {
    let path = scratch("outbox-wait");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    let seq = store
        .write_tx(|tx| {
            tx.insert_outbox(&yomi_storage::OutboxInsert {
                target_kind: 2,
                target_local: 3,
                op_kind: 2,
                payload: b"m",
                now_ms: 11,
            })
        })
        .unwrap();
    let mut worker = yomi_outbox::OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.park_waiting_remote(
                tx,
                seq,
                claimed.2,
                yomi_id::EntityKey {
                    kind: yomi_id::EntityKind(1),
                    local_raw: 9,
                },
            )?;
            tx.insert_id(&yomi_storage::IdRow {
                kind: 1,
                local: 9,
                shape: yomi_storage::RemoteShape::Int64,
                parent_kind: 0,
                parent_local: 0,
                remote_int: 90,
                remote_text: String::new(),
            })?;
            worker.on_remote_bound(
                tx,
                yomi_id::EntityKey {
                    kind: yomi_id::EntityKind(1),
                    local_raw: 9,
                },
                12,
            )?;
            Ok(())
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    let state = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert_eq!(state.status, 0);
    assert!(state.claimable);
    assert_eq!(state.attempts, 0);
    assert_eq!(state.waiting_kind, None);
}

#[test]
fn encrypted_complete_ack_round_trip() {
    let path = scratch("ack-marker");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    let payload = yomi_id::LocalPayload::encode(
        1,
        yomi_id::EntityKey {
            kind: yomi_id::EntityKind(1),
            local_raw: 9,
        },
        &[],
    )
    .unwrap();
    let seq = store
        .write_tx(|tx| {
            tx.insert_outbox(&yomi_storage::OutboxInsert {
                target_kind: 1,
                target_local: 9,
                op_kind: 1,
                payload: payload.as_bytes(),
                now_ms: 11,
            })
        })
        .unwrap();
    let mut worker = yomi_outbox::OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.complete_ack(tx, seq, claimed.2, Some("ok"))?;
            Ok(())
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .read_tx(|rx| {
            assert_eq!(rx.ack_marker(1, 9)?.as_deref(), Some("ok"));
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_none());
}

#[test]
fn right_key_reads_committed_rows() {
    let path = scratch("right");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store.write_tx(|tx| tx.insert_id(&int_row(1, 42))).unwrap();
    store.quiesce(1_000).unwrap();
    let store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.id_by_local(1, 1))
            .unwrap()
            .map(|row| row.remote_int),
        Some(42)
    );
}

#[test]
fn wrong_or_missing_key_fails_closed() {
    let path = scratch("wrong");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store.write_tx(|tx| tx.insert_id(&int_row(1, 42))).unwrap();
    store.quiesce(1_000).unwrap();
    assert_eq!(
        must_err(NativeStore::open_with_key(
            &path,
            SCHEMA_VERSION,
            Some(&WRONG)
        )),
        StorageError::Corrupt
    );
    assert_eq!(
        must_err(NativeStore::open(&path, SCHEMA_VERSION)),
        StorageError::Corrupt
    );
}

#[test]
fn schema_too_new_encrypted_hot_wal_keeps_checkpointed_files() {
    let path = scratch("too-new-main-src");
    let mut store = migrated_keyed(&path);
    checkpoint(store.connection().unwrap());
    store
        .connection()
        .unwrap()
        .execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1))
        .unwrap();
    checkpoint(store.connection().unwrap());
    store.write_tx(|tx| tx.insert_id(&int_row(2, 8))).unwrap();
    let frozen = freeze_hot(&path, "too-new-main");
    drop(store);
    assert_too_new_leaves_files(&frozen);
}

#[test]
fn schema_too_new_encrypted_hot_wal_keeps_wal_only_version() {
    let path = scratch("too-new-wal-src");
    let mut store = migrated_keyed(&path);
    checkpoint(store.connection().unwrap());
    store
        .connection()
        .unwrap()
        .execute_batch("PRAGMA wal_autocheckpoint = 0")
        .unwrap();
    store
        .connection()
        .unwrap()
        .execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1))
        .unwrap();
    store.write_tx(|tx| tx.insert_id(&int_row(2, 8))).unwrap();
    let main_only = scratch("too-new-wal-main");
    copy_file(&path, &main_only);
    let stale = NativeStore::open_with_key(&main_only, SCHEMA_VERSION, Some(&KEY)).unwrap();
    assert_eq!(
        stale
            .connection()
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        i64::from(SCHEMA_VERSION)
    );
    drop(stale);
    let frozen = freeze_hot(&path, "too-new-wal");
    drop(store);
    assert_too_new_leaves_files(&frozen);
}

#[cfg(unix)]
#[test]
fn preflight_snapshot_is_private_on_unix() {
    let path = scratch("preflight-mode");
    let store = migrated_keyed(&path);
    let (dir, files) = super::preflight::unix_snapshot_modes(&path).unwrap();
    drop(store);
    assert_eq!(dir, 0o700);
    assert!(files.len() >= 2);
    for mode in files {
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn encrypted_quiesce_drops_fcntl_locks() {
    let path = scratch("enc-lock");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store.write_tx(|tx| tx.insert_id(&int_row(1, 7))).unwrap();
    store.quiesce(1_000).unwrap();
    assert!(!super::tests_quiesce::any_locks_held(&path));
    let store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.id_by_local(1, 1))
            .unwrap()
            .map(|row| row.remote_int),
        Some(7)
    );
}

fn migrated_keyed(path: &Path) -> NativeStore {
    let mut store = NativeStore::open_with_key(path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store.write_tx(|tx| tx.insert_id(&int_row(1, 42))).unwrap();
    store
}

fn checkpoint(conn: &rusqlite::Connection) {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        let _: i64 = row.get(0)?;
        Ok(())
    })
    .unwrap();
}

fn freeze_hot(path: &Path, name: &str) -> PathBuf {
    let frozen = scratch(name);
    copy_file(path, &frozen);
    copy_file(&suffix(path, "-wal"), &suffix(&frozen, "-wal"));
    copy_file(&suffix(path, "-shm"), &suffix(&frozen, "-shm"));
    frozen
}

fn assert_too_new_leaves_files(path: &Path) {
    let main = read_file(path);
    let wal = read_file(&suffix(path, "-wal"));
    let shm = read_file(&suffix(path, "-shm"));
    assert!(!wal.is_empty());
    assert!(!shm.is_empty());
    assert_eq!(
        must_err(NativeStore::open_with_key(path, SCHEMA_VERSION, Some(&KEY))),
        StorageError::SchemaTooNew {
            disk: SCHEMA_VERSION + 1,
            supported: SCHEMA_VERSION
        }
    );
    assert_same(path, &main);
    assert_same(&suffix(path, "-wal"), &wal);
    assert_same(&suffix(path, "-shm"), &shm);
}

fn assert_same(path: &Path, before: &[u8]) {
    let after = read_file(path);
    assert_eq!(after.len(), before.len());
    assert_eq!(after, before);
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

fn must_err<T>(result: Result<T, StorageError>) -> StorageError {
    match result {
        Ok(_) => panic!("expected storage error"),
        Err(err) => err,
    }
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f013-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(suffix(&path, "-wal"));
    let _ = std::fs::remove_file(suffix(&path, "-shm"));
    let _ = std::fs::remove_file(suffix(&path, "-journal"));
    path
}

fn suffix(path: &Path, tail: &str) -> PathBuf {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(tail.as_bytes());
    PathBuf::from(OsStr::from_bytes(&bytes))
}

#[allow(clippy::disallowed_methods)]
fn read_file(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

#[allow(clippy::disallowed_methods)]
fn copy_file(from: &Path, to: &Path) {
    std::fs::copy(from, to).unwrap();
}
