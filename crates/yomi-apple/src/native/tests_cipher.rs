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
fn encrypted_quiesce_drops_fcntl_locks() {
    let path = scratch("enc-lock");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store.write_tx(|tx| tx.insert_id(&int_row(1, 7))).unwrap();
    store.quiesce(1_000).unwrap();
    assert_eq!(super::tests_quiesce::pid_locks(&path), 0);
    let store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.id_by_local(1, 1))
            .unwrap()
            .map(|row| row.remote_int),
        Some(7)
    );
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
