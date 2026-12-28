use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use yomi_storage::{
    BlobHostHook, BlobId, BlobMeta, BlobPort, EvictionClass, SCHEMA_VERSION, StorageError,
    StoragePort,
};

use super::blob::NativeBlobStore;
use super::store::NativeStore;

struct RecHook {
    deleted: Vec<BlobId>,
    fail: Option<BlobId>,
}

impl RecHook {
    fn new() -> Self {
        Self {
            deleted: Vec::new(),
            fail: None,
        }
    }
}

impl BlobHostHook for RecHook {
    fn delete_blob(&mut self, id: BlobId) -> Result<(), StorageError> {
        if self.fail == Some(id) {
            return Err(StorageError::Io);
        }
        self.deleted.push(id);
        Ok(())
    }
}

fn id(byte: u8) -> BlobId {
    BlobId([byte; 16])
}

fn meta(byte: u8, len: u64, class: EvictionClass, access: u64) -> BlobMeta {
    BlobMeta {
        id: id(byte),
        byte_len: len,
        class,
        last_access_ms: access,
    }
}

fn open_blobs(path: &Path) -> NativeBlobStore<RecHook> {
    NativeBlobStore::open(path, RecHook::new()).unwrap()
}

#[test]
fn put_stat_and_reopen_keep_metadata() {
    let path = scratch("reopen");
    let kept = meta(1, 12, EvictionClass::Avatar, 44);
    {
        let mut store = open_blobs(&path);
        store.put_stream_handle(kept).unwrap();
        assert_eq!(store.stat(kept.id), Some(kept));
    }
    let store = open_blobs(&path);
    assert_eq!(store.stat(kept.id), Some(kept));
}

#[test]
fn budget_evicts_class_then_age_then_id() {
    let path = scratch("order");
    let mut store = open_blobs(&path);
    store
        .put_stream_handle(meta(1, 10, EvictionClass::Avatar, 1))
        .unwrap();
    store
        .put_stream_handle(meta(2, 10, EvictionClass::MediaPreview, 1))
        .unwrap();
    store
        .put_stream_handle(meta(3, 10, EvictionClass::FullMedia, 1))
        .unwrap();
    store
        .put_stream_handle(meta(4, 10, EvictionClass::TempUpload, 9))
        .unwrap();
    store
        .put_stream_handle(meta(5, 10, EvictionClass::TempUpload, 3))
        .unwrap();
    store
        .put_stream_handle(meta(6, 10, EvictionClass::TempUpload, 3))
        .unwrap();
    store
        .put_stream_handle(meta(7, 10, EvictionClass::Pinned, 0))
        .unwrap();

    assert_eq!(store.evict_to_budget(60), 1);
    assert!(store.stat(id(5)).is_none());
    assert_eq!(store.hook.deleted, vec![id(5)]);

    assert_eq!(store.evict_to_budget(50), 1);
    assert!(store.stat(id(6)).is_none());

    assert_eq!(store.evict_to_budget(40), 1);
    assert!(store.stat(id(4)).is_none());

    assert_eq!(store.evict_to_budget(30), 1);
    assert!(store.stat(id(3)).is_none());

    assert_eq!(store.evict_to_budget(20), 1);
    assert!(store.stat(id(2)).is_none());

    assert_eq!(store.evict_to_budget(10), 1);
    assert!(store.stat(id(1)).is_none());
    assert_eq!(store.stat(id(7)).unwrap().class, EvictionClass::Pinned);
    assert_eq!(
        store.hook.deleted,
        vec![id(5), id(6), id(4), id(3), id(2), id(1)]
    );
}

#[test]
fn pinned_survives_zero_budget() {
    let path = scratch("pinned");
    let mut store = open_blobs(&path);
    store
        .put_stream_handle(meta(1, 40, EvictionClass::Pinned, 0))
        .unwrap();
    store
        .put_stream_handle(meta(2, 10, EvictionClass::TempUpload, 1))
        .unwrap();
    assert_eq!(store.evict_to_budget(0), 1);
    assert!(store.stat(id(2)).is_none());
    assert_eq!(store.stat(id(1)).unwrap().byte_len, 40);
    assert_eq!(store.evict_to_budget(0), 0);
    assert_eq!(store.hook.deleted, vec![id(2)]);
}

#[test]
fn remove_is_idempotent_and_calls_the_hook() {
    let path = scratch("remove");
    let mut store = open_blobs(&path);
    store
        .put_stream_handle(meta(9, 8, EvictionClass::FullMedia, 2))
        .unwrap();
    store.remove(id(9)).unwrap();
    assert!(store.stat(id(9)).is_none());
    store.remove(id(9)).unwrap();
    assert_eq!(store.hook.deleted, vec![id(9)]);
}

#[test]
fn hook_failure_keeps_the_row() {
    let path = scratch("hook-fail");
    let mut store = open_blobs(&path);
    store
        .put_stream_handle(meta(3, 8, EvictionClass::TempUpload, 1))
        .unwrap();
    store.hook.fail = Some(id(3));
    assert_eq!(store.remove(id(3)), Err(StorageError::Io));
    assert_eq!(store.stat(id(3)).unwrap().byte_len, 8);
    assert_eq!(store.evict_to_budget(0), 0);
    assert_eq!(store.stat(id(3)).unwrap().byte_len, 8);
    assert!(store.hook.deleted.is_empty());
}

#[test]
fn schema_stores_no_blob_payload() {
    let path = scratch("schema");
    let store = open_blobs(&path);
    let conn = store.connection().unwrap();
    let mut stmt = conn.prepare("PRAGMA table_info(blob_meta)").unwrap();
    let cols: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    assert_eq!(
        cols,
        vec![
            ("id".into(), "BLOB".into()),
            ("byte_len".into(), "INTEGER".into()),
            ("class".into(), "INTEGER".into()),
            ("last_access_ms".into(), "INTEGER".into()),
        ]
    );
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE name = 'blob_meta'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(sql.contains("length(id) = 16"));
    assert!(!sql.to_ascii_lowercase().contains("payload"));
}

#[test]
fn schema_too_new_blob_open_writes_zero_bytes() {
    let path = scratch("too-new");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1))
        .unwrap();
    conn.close().unwrap();
    let before = read_file(&path);
    let err = match NativeBlobStore::open(&path, RecHook::new()) {
        Ok(_) => panic!("expected schema too new"),
        Err(err) => err,
    };
    assert_eq!(
        err,
        StorageError::SchemaTooNew {
            disk: SCHEMA_VERSION + 1,
            supported: SCHEMA_VERSION
        }
    );
    assert_eq!(read_file(&path), before);
    assert!(absent(&suffix(&path, "-wal")));
    assert!(absent(&suffix(&path, "-shm")));
}

#[test]
fn migrated_store_creates_blob_meta() {
    let path = scratch("migrate-blob");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &yomi_storage::ID_MIGRATIONS)
        .unwrap();
    let conn = store.connection().unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, i64::from(SCHEMA_VERSION));
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name = 'blob_meta'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f014-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(suffix(&path, "-wal"));
    let _ = std::fs::remove_file(suffix(&path, "-shm"));
    let _ = std::fs::remove_file(suffix(&path, "-journal"));
    path
}

#[allow(clippy::disallowed_methods)]
fn absent(path: &Path) -> bool {
    match std::fs::exists(path) {
        Ok(found) => !found,
        Err(_) => false,
    }
}

#[allow(clippy::disallowed_methods)]
fn read_file(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn suffix(path: &Path, tail: &str) -> PathBuf {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(tail.as_bytes());
    PathBuf::from(OsStr::from_bytes(&bytes))
}
