use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use yomi_prim::Counter;
use yomi_storage::{
    BlobHostHook, BlobId, BlobMeta, BlobPort, EvictionClass, ID_MIGRATIONS, IdRow, RemoteShape,
    SCHEMA_VERSION, StorageError, StoragePort,
};

use super::store::NativeStore;
use super::tests_quiesce::any_locks_held;

pub(super) struct RecHook {
    pub(super) deleted: Vec<BlobId>,
    pub(super) fail: Option<BlobId>,
}

impl RecHook {
    pub(super) fn new() -> Self {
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
        if !self.deleted.contains(&id) {
            self.deleted.push(id);
        }
        Ok(())
    }
}

pub(super) fn id(byte: u8) -> BlobId {
    BlobId([byte; 16])
}

pub(super) fn meta(byte: u8, len: u64, class: EvictionClass, access: u64) -> BlobMeta {
    BlobMeta {
        id: id(byte),
        byte_len: len,
        class,
        last_access_ms: access,
    }
}

pub(super) fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[test]
fn put_stat_and_reopen_keep_metadata() {
    let path = scratch("reopen");
    let kept = meta(1, 12, EvictionClass::Avatar, 44);
    {
        let mut store = migrated(&path);
        let mut hook = RecHook::new();
        store
            .blobs(&mut hook)
            .unwrap()
            .put_stream_handle(kept)
            .unwrap();
        assert_eq!(
            store.blobs(&mut hook).unwrap().stat(kept.id).unwrap(),
            Some(kept)
        );
        store.quiesce(1_000).unwrap();
    }
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    let mut hook = RecHook::new();
    assert_eq!(
        store.blobs(&mut hook).unwrap().stat(kept.id).unwrap(),
        Some(kept)
    );
}

#[test]
fn budget_evicts_class_then_age_then_id() {
    let path = scratch("order");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    {
        let mut blobs = store.blobs(&mut hook).unwrap();
        blobs
            .put_stream_handle(meta(1, 10, EvictionClass::Avatar, 1))
            .unwrap();
        blobs
            .put_stream_handle(meta(2, 10, EvictionClass::MediaPreview, 1))
            .unwrap();
        blobs
            .put_stream_handle(meta(3, 10, EvictionClass::FullMedia, 1))
            .unwrap();
        blobs
            .put_stream_handle(meta(4, 10, EvictionClass::TempUpload, 9))
            .unwrap();
        blobs
            .put_stream_handle(meta(5, 10, EvictionClass::TempUpload, 3))
            .unwrap();
        blobs
            .put_stream_handle(meta(6, 10, EvictionClass::TempUpload, 3))
            .unwrap();
        blobs
            .put_stream_handle(meta(7, 10, EvictionClass::Pinned, 0))
            .unwrap();

        assert_eq!(blobs.evict_to_budget(60).unwrap(), 1);
        assert!(blobs.stat(id(5)).unwrap().is_none());
        assert_eq!(blobs.evict_to_budget(50).unwrap(), 1);
        assert!(blobs.stat(id(6)).unwrap().is_none());
        assert_eq!(blobs.evict_to_budget(40).unwrap(), 1);
        assert!(blobs.stat(id(4)).unwrap().is_none());
        assert_eq!(blobs.evict_to_budget(30).unwrap(), 1);
        assert!(blobs.stat(id(3)).unwrap().is_none());
        assert_eq!(blobs.evict_to_budget(20).unwrap(), 1);
        assert!(blobs.stat(id(2)).unwrap().is_none());
        assert_eq!(blobs.evict_to_budget(10).unwrap(), 1);
        assert!(blobs.stat(id(1)).unwrap().is_none());
        assert_eq!(
            blobs.stat(id(7)).unwrap().unwrap().class,
            EvictionClass::Pinned
        );
        assert_eq!(blobs.blob_count(Counter::BlobEvictions), 6);
    }
    assert_eq!(hook.deleted, vec![id(5), id(6), id(4), id(3), id(2), id(1)]);
}

#[test]
fn pinned_survives_zero_budget() {
    let path = scratch("pinned");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    {
        let mut blobs = store.blobs(&mut hook).unwrap();
        blobs
            .put_stream_handle(meta(1, 40, EvictionClass::Pinned, 0))
            .unwrap();
        blobs
            .put_stream_handle(meta(2, 10, EvictionClass::TempUpload, 1))
            .unwrap();
        assert_eq!(blobs.evict_to_budget(0).unwrap(), 1);
        assert!(blobs.stat(id(2)).unwrap().is_none());
        assert_eq!(blobs.stat(id(1)).unwrap().unwrap().byte_len, 40);
        assert_eq!(blobs.evict_to_budget(0).unwrap(), 0);
    }
    assert_eq!(hook.deleted, vec![id(2)]);
}

#[test]
fn remove_is_idempotent_and_calls_the_hook() {
    let path = scratch("remove");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    {
        let mut blobs = store.blobs(&mut hook).unwrap();
        blobs
            .put_stream_handle(meta(9, 8, EvictionClass::FullMedia, 2))
            .unwrap();
        blobs.remove(id(9)).unwrap();
        assert!(blobs.stat(id(9)).unwrap().is_none());
        blobs.remove(id(9)).unwrap();
    }
    assert_eq!(hook.deleted, vec![id(9)]);
}

#[test]
fn hook_failure_keeps_the_row() {
    let path = scratch("hook-fail");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    hook.fail = Some(id(3));
    let mut blobs = store.blobs(&mut hook).unwrap();
    blobs
        .put_stream_handle(meta(3, 8, EvictionClass::TempUpload, 1))
        .unwrap();
    assert_eq!(blobs.remove(id(3)), Err(StorageError::Io));
    assert_eq!(blobs.stat(id(3)).unwrap().unwrap().byte_len, 8);
    assert_eq!(blobs.evict_to_budget(0), Err(StorageError::Io));
    assert_eq!(blobs.stat(id(3)).unwrap().unwrap().byte_len, 8);
}

#[test]
fn schema_stores_no_blob_payload() {
    let path = scratch("schema");
    let store = migrated(&path);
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
            ("pending".into(), "INTEGER".into()),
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
    let err = match NativeStore::open(&path, SCHEMA_VERSION) {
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
    let store = migrated(&path);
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

#[test]
fn upsert_updates_without_duplicating_rows() {
    let path = scratch("upsert");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    {
        let mut blobs = store.blobs(&mut hook).unwrap();
        blobs
            .put_stream_handle(meta(4, 8, EvictionClass::TempUpload, 1))
            .unwrap();
        let updated = meta(4, 20, EvictionClass::Avatar, 9);
        blobs.put_stream_handle(updated).unwrap();
        assert_eq!(blobs.stat(id(4)).unwrap(), Some(updated));
    }
    let count: i64 = store
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM blob_meta", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn v1_rows_survive_the_blob_migration() {
    let path = scratch("v1");
    let mut store = NativeStore::open(&path, 1).unwrap();
    store.run_migrations(1, &ID_MIGRATIONS[..1]).unwrap();
    store
        .write_tx(|tx| {
            tx.insert_id(&IdRow {
                kind: 1,
                local: 7,
                shape: RemoteShape::Int64,
                parent_kind: 0,
                parent_local: 0,
                remote_int: 70,
                remote_text: String::new(),
            })
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.id_by_local(1, 7))
            .unwrap()
            .map(|row| row.remote_int),
        Some(70)
    );
    let conn = store.connection().unwrap();
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('blob_meta', 'blob_meta_evict')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 2);
}

#[test]
fn quiesce_releases_locks_after_blob_ops() {
    let path = scratch("quiesce-blob");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    {
        let mut blobs = store.blobs(&mut hook).unwrap();
        blobs
            .put_stream_handle(meta(1, 8, EvictionClass::Avatar, 1))
            .unwrap();
        assert!(any_locks_held(&path));
    }
    store.quiesce(1_000).unwrap();
    assert!(!any_locks_held(&path));
    let mut hook = RecHook::new();
    assert_eq!(store.blobs(&mut hook).err(), Some(StorageError::Closed));
}

#[allow(clippy::disallowed_methods)]
pub(super) fn scratch(name: &str) -> PathBuf {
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
