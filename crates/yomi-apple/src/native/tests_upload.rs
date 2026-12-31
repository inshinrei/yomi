use yomi_storage::{
    BlobId, ID_MIGRATIONS, LIST_UPLOAD_SQL, OUTBOX_READY_SQL, SCHEMA_VERSION,
    SELECT_UPLOAD_PARENT_SQL, StoragePort,
};

use super::store::NativeStore;
use super::tests_blob::scratch;
use super::tests_tx::explain;

fn migrated(path: &std::path::Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[test]
fn v7_rows_survive_the_upload_migration() {
    let path = scratch("v7-upload");
    let mut store = NativeStore::open(&path, 7).unwrap();
    store.run_migrations(7, &ID_MIGRATIONS[..7]).unwrap();
    store.quiesce(1_000).unwrap();
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
        .write_tx(|tx| {
            tx.insert_upload(&yomi_storage::UploadInsert {
                parent_kind: 1,
                parent_local: 11,
                blob: BlobId([1; 16]),
                total_bytes: 16,
                chunk_bytes: 8,
                create_url: "/v1/uploads",
                now_ms: 1,
            })?;
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.upload_parent_held(1, 11)).unwrap());
    let row = store.read_tx(|rx| rx.upload_row(1)).unwrap().unwrap();
    assert_eq!(row.acked_offset, 0);
    assert!(row.upload_url.is_none());
}

#[test]
fn claim_and_upload_plans_use_indexes() {
    let path = scratch("upload-plan");
    let store = migrated(&path);
    let ready = explain(&store, OUTBOX_READY_SQL);
    assert!(ready.contains("SEARCH"), "{ready}");
    assert!(ready.contains("outbox_claim"), "{ready}");
    assert!(!ready.contains("SCAN TABLE outbox"), "{ready}");
    let barrier = explain(&store, SELECT_UPLOAD_PARENT_SQL);
    assert!(barrier.contains("SEARCH"), "{barrier}");
    assert!(barrier.contains("upload_job_parent"), "{barrier}");
    let ready_plan = explain(&store, yomi_storage::OUTBOX_READY_SQL);
    assert!(ready_plan.contains("upload_job_parent"), "{ready_plan}");
    let uploads = explain(&store, LIST_UPLOAD_SQL);
    assert!(uploads.contains("upload_job_created"), "{uploads}");
    assert!(!uploads.contains("SCAN TABLE upload_job"), "{uploads}");
    assert!(!uploads.contains("TEMP B-TREE"), "{uploads}");
}
