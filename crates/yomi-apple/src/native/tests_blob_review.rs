use yomi_storage::{
    BlobPort, EvictionClass, MARK_BLOB_PENDING_SQL, SCHEMA_VERSION, StorageError, StoragePort,
};

use super::store::NativeStore;
use super::tests_blob::{RecHook, id, meta, migrated, scratch};

#[test]
fn touch_promotes_an_older_blob_ahead_of_newer_peers() {
    let path = scratch("touch");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    let mut blobs = store.blobs(&mut hook).unwrap();
    blobs
        .put_stream_handle(meta(1, 10, EvictionClass::TempUpload, 1))
        .unwrap();
    blobs
        .put_stream_handle(meta(2, 10, EvictionClass::TempUpload, 2))
        .unwrap();
    assert!(blobs.touch(id(1), 9).unwrap());
    assert_eq!(blobs.evict_to_budget(10).unwrap(), 1);
    assert!(blobs.stat(id(2)).unwrap().is_none());
    assert_eq!(blobs.stat(id(1)).unwrap().unwrap().last_access_ms, 9);
}

#[test]
fn two_max_rows_evict_without_sum_overflow() {
    let path = scratch("sum");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    let mut blobs = store.blobs(&mut hook).unwrap();
    blobs
        .put_stream_handle(meta(1, i64::MAX as u64, EvictionClass::TempUpload, 1))
        .unwrap();
    blobs
        .put_stream_handle(meta(2, i64::MAX as u64, EvictionClass::TempUpload, 2))
        .unwrap();
    assert_eq!(blobs.evict_to_budget(0).unwrap(), 2);
    assert!(blobs.stat(id(1)).unwrap().is_none());
    assert!(blobs.stat(id(2)).unwrap().is_none());
}

#[test]
fn hook_failure_still_evicts_later_candidates() {
    let path = scratch("hook-mid");
    let mut store = migrated(&path);
    let mut hook = RecHook::new();
    hook.fail = Some(id(1));
    {
        let mut blobs = store.blobs(&mut hook).unwrap();
        blobs
            .put_stream_handle(meta(1, 10, EvictionClass::TempUpload, 1))
            .unwrap();
        blobs
            .put_stream_handle(meta(2, 10, EvictionClass::TempUpload, 2))
            .unwrap();
        assert_eq!(blobs.evict_to_budget(0), Err(StorageError::Io));
        assert_eq!(blobs.stat(id(1)).unwrap().unwrap().byte_len, 10);
        assert!(blobs.stat(id(2)).unwrap().is_none());
    }
    assert_eq!(hook.deleted, vec![id(2)]);
}

#[test]
fn pending_delete_recovers_on_reopen() {
    let path = scratch("pending");
    {
        let mut store = migrated(&path);
        let mut hook = RecHook::new();
        store
            .blobs(&mut hook)
            .unwrap()
            .put_stream_handle(meta(8, 8, EvictionClass::FullMedia, 1))
            .unwrap();
        store
            .connection()
            .unwrap()
            .execute(MARK_BLOB_PENDING_SQL, rusqlite::params![&id(8).0[..]])
            .unwrap();
        store.quiesce(1_000).unwrap();
    }
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &yomi_storage::ID_MIGRATIONS)
        .unwrap();
    let mut hook = RecHook::new();
    {
        let blobs = store.blobs(&mut hook).unwrap();
        assert!(blobs.stat(id(8)).unwrap().is_none());
    }
    assert_eq!(hook.deleted, vec![id(8)]);
}

#[test]
fn eviction_plan_uses_the_index_without_a_temp_btree() {
    let path = scratch("plan");
    let store = migrated(&path);
    let conn = store.connection().unwrap();
    let mut stmt = conn.prepare(yomi_storage::EVICT_BLOB_PLAN_SQL).unwrap();
    let rows: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(3))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    let plan = rows.join("\n");
    assert!(
        plan.contains("blob_meta_evict"),
        "plan missed the eviction index: {plan}"
    );
    assert!(
        !plan.contains("USE TEMP B-TREE"),
        "plan sorted with a temp b-tree: {plan}"
    );
}

#[test]
fn closed_stat_and_remove_return_closed() {
    let path = scratch("closed");
    let mut store = migrated(&path);
    store.quiesce(1_000).unwrap();
    let mut hook = RecHook::new();
    assert_eq!(store.blobs(&mut hook).err(), Some(StorageError::Closed));
}

#[cfg(feature = "encryption-sqlite3mc")]
#[test]
fn encrypted_blob_open_requires_the_right_key() {
    const KEY: [u8; 32] = [0x11; 32];
    const WRONG: [u8; 32] = [0x22; 32];
    let path = scratch("cipher-blob");
    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &yomi_storage::ID_MIGRATIONS)
        .unwrap();
    let kept = meta(3, 12, EvictionClass::Avatar, 4);
    let mut hook = RecHook::new();
    store
        .blobs(&mut hook)
        .unwrap()
        .put_stream_handle(kept)
        .unwrap();
    store.quiesce(1_000).unwrap();

    let mut store = NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&KEY)).unwrap();
    let mut hook = RecHook::new();
    assert_eq!(
        store.blobs(&mut hook).unwrap().stat(kept.id).unwrap(),
        Some(kept)
    );
    store.quiesce(1_000).unwrap();

    assert_eq!(
        NativeStore::open_with_key(&path, SCHEMA_VERSION, Some(&WRONG)).err(),
        Some(StorageError::Corrupt)
    );
    assert_eq!(
        NativeStore::open(&path, SCHEMA_VERSION).err(),
        Some(StorageError::Corrupt)
    );
}
