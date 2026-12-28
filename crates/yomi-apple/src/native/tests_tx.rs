use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use yomi_storage::{
    ID_MIGRATIONS, IdRow, RemoteKey, RemoteShape, SCHEMA_VERSION, StorageError, StoragePort,
};

use super::sql::{SELECT_BY_LOCAL, SELECT_BY_REMOTE};
use super::store::NativeStore;

#[test]
fn rollback_leaves_no_partial_rows() {
    let path = scratch("rollback");
    let mut store = migrated(&path);
    store.write_tx(|tx| tx.insert_id(&int_row(1, 1))).unwrap();
    let err = must_err(store.write_tx(|tx| -> Result<(), StorageError> {
        tx.insert_id(&int_row(2, 2))?;
        Err(StorageError::Io)
    }));
    assert_eq!(err, StorageError::Io);
    assert!(store.read_tx(|rx| rx.id_by_local(1, 1)).unwrap().is_some());
    assert!(store.read_tx(|rx| rx.id_by_local(1, 2)).unwrap().is_none());
}

#[test]
fn panic_in_write_tx_rolls_back() {
    let path = scratch("panic");
    let mut store = migrated(&path);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let row = int_row(4, 4);
        let _: Result<(), StorageError> = store.write_tx(|tx| {
            tx.insert_id(&row).unwrap();
            panic!("rollback");
        });
    }));
    assert!(panicked.is_err());
    drop(store);
    let store = migrated(&path);
    assert!(store.read_tx(|rx| rx.id_by_local(1, 4)).unwrap().is_none());
}

#[test]
fn immediate_lock_blocks_a_second_writer() {
    let path = scratch("lock");
    let mut store = migrated(&path);
    store
        .write_tx(|_tx| {
            let other = Connection::open(&path).unwrap();
            other.execute_batch("PRAGMA busy_timeout = 0").unwrap();
            let err = other.execute_batch("BEGIN IMMEDIATE").unwrap_err();
            assert!(busy(&err), "{err}");
            Ok(())
        })
        .unwrap();
}

#[test]
fn local_lookup_is_not_a_scan() {
    let path = scratch("plan-local");
    let store = migrated(&path);
    let plan = explain(&store, SELECT_BY_LOCAL);
    assert!(plan.contains("SEARCH"), "{plan}");
    assert!(!plan.contains("SCAN"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

#[test]
fn remote_lookup_is_not_a_scan() {
    let path = scratch("plan-remote");
    let store = migrated(&path);
    let plan = explain(&store, SELECT_BY_REMOTE);
    assert!(plan.contains("SEARCH"), "{plan}");
    assert!(plan.contains("id_map_remote"), "{plan}");
    assert!(!plan.contains("SCAN"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

#[test]
fn duplicate_remote_is_a_constraint() {
    let path = scratch("dup");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            tx.insert_id(&int_row(1, 9))?;
            assert_eq!(tx.insert_id(&int_row(2, 9)), Err(StorageError::Constraint));
            Ok(())
        })
        .unwrap();
    let kept = store.read_tx(|rx| rx.id_by_local(1, 1)).unwrap().unwrap();
    assert_eq!(kept.remote_int, 9);
    assert!(store.read_tx(|rx| rx.id_by_local(1, 2)).unwrap().is_none());
}

#[test]
fn noncanonical_row_is_constraint() {
    let path = scratch("reject");
    let mut store = migrated(&path);
    let row = IdRow {
        kind: 1,
        local: 3,
        shape: RemoteShape::Text,
        parent_kind: 0,
        parent_local: 0,
        remote_int: 1,
        remote_text: String::from("a"),
    };
    let err = must_err(store.write_tx(|tx| tx.insert_id(&row)));
    assert_eq!(err, StorageError::Constraint);
    assert!(store.read_tx(|rx| rx.id_by_local(1, 3)).unwrap().is_none());
}

#[test]
fn high_bit_local_round_trips() {
    let path = scratch("high-bit");
    let mut store = migrated(&path);
    let local = 1u64 << 63;
    let row = int_row(local, -1);
    store.write_tx(|tx| tx.insert_id(&row)).unwrap();
    let got = store
        .read_tx(|rx| rx.id_by_local(1, local))
        .unwrap()
        .unwrap();
    assert_eq!(got, row);
    let key = RemoteKey {
        kind: 1,
        shape: RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: -1,
        remote_text: String::new(),
    };
    assert_eq!(
        store.read_tx(|rx| rx.id_by_remote(&key)).unwrap(),
        Some(local)
    );
}

#[test]
fn read_tx_keeps_its_snapshot() {
    let path = scratch("snapshot");
    let mut store = migrated(&path);
    store.write_tx(|tx| tx.insert_id(&int_row(1, 1))).unwrap();
    store
        .read_tx(|rx| {
            assert!(rx.id_by_local(1, 1)?.is_some());
            let other = Connection::open(&path).unwrap();
            other
                .execute("DELETE FROM id_map WHERE kind = 1 AND local = 1", [])
                .unwrap();
            other
                .execute(
                    "INSERT INTO id_map (
                        kind, local, shape, parent_kind, parent_local, remote_int, remote_text
                    ) VALUES (1, 2, 1, 0, 0, 2, '')",
                    [],
                )
                .unwrap();
            assert!(rx.id_by_local(1, 1)?.is_some());
            assert!(rx.id_by_local(1, 2)?.is_none());
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.id_by_local(1, 1)).unwrap().is_none());
    let kept = store.read_tx(|rx| rx.id_by_local(1, 2)).unwrap().unwrap();
    assert_eq!(kept.remote_int, 2);
}

#[test]
fn remote_uniqueness_follows_shape_and_parent() {
    let path = scratch("unique");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            tx.insert_id(&scoped(1, 7, 9, 4))?;
            tx.insert_id(&scoped(2, 8, 9, 4))?;
            assert_eq!(
                tx.insert_id(&scoped(3, 7, 9, 4)),
                Err(StorageError::Constraint)
            );
            tx.insert_id(&text_row(4, "same"))?;
            assert_eq!(
                tx.insert_id(&text_row(5, "same")),
                Err(StorageError::Constraint)
            );
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.id_by_local(1, 1)).unwrap().is_some());
    assert!(store.read_tx(|rx| rx.id_by_local(1, 2)).unwrap().is_some());
    assert!(store.read_tx(|rx| rx.id_by_local(1, 3)).unwrap().is_none());
    assert!(store.read_tx(|rx| rx.id_by_local(1, 4)).unwrap().is_some());
    assert!(store.read_tx(|rx| rx.id_by_local(1, 5)).unwrap().is_none());
}

#[test]
fn delete_id_reports_whether_a_row_was_removed() {
    let path = scratch("delete");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            tx.insert_id(&int_row(1, 1))?;
            assert!(tx.delete_id(1, 1)?);
            assert!(!tx.delete_id(1, 1)?);
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.id_by_local(1, 1)).unwrap().is_none());
}

fn must_err<T>(result: Result<T, StorageError>) -> StorageError {
    match result {
        Ok(_) => panic!("expected storage error"),
        Err(err) => err,
    }
}

fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

fn scoped(local: u64, parent_kind: u16, parent_local: u64, remote: i64) -> IdRow {
    IdRow {
        kind: 1,
        local,
        shape: RemoteShape::Scoped,
        parent_kind,
        parent_local,
        remote_int: remote,
        remote_text: String::new(),
    }
}

fn text_row(local: u64, text: &str) -> IdRow {
    IdRow {
        kind: 1,
        local,
        shape: RemoteShape::Text,
        parent_kind: 0,
        parent_local: 0,
        remote_int: 0,
        remote_text: String::from(text),
    }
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

pub(super) fn explain(store: &NativeStore, sql: &str) -> String {
    let conn = store.connection().unwrap();
    let query = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn.prepare(&query).unwrap();
    let count = stmt.parameter_count();
    let mut rows = stmt
        .query(rusqlite::params_from_iter(std::iter::repeat_n(0i64, count)))
        .unwrap();
    let mut text = String::new();
    while let Some(row) = rows.next().unwrap() {
        let detail: String = row.get(3).unwrap();
        text.push_str(&detail);
        text.push('\n');
    }
    text
}

fn busy(err: &rusqlite::Error) -> bool {
    match err {
        rusqlite::Error::SqliteFailure(code, _) => {
            let primary = code.extended_code.get() & 0xff;
            primary == rusqlite::ffi::SQLITE_BUSY || primary == rusqlite::ffi::SQLITE_LOCKED
        }
        _ => false,
    }
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f011-{name}-{}", std::process::id()));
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
