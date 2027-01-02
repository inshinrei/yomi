#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

mod apply;
mod blob;
mod edge;
mod error;
mod http_url;
mod plan;
mod port;
mod row;
mod schema;
mod schema_ack;
mod schema_page;
mod schema_parent;
mod schema_poll;
mod schema_rank;
mod schema_upload;
mod upload;

pub use apply::{
    EntityParentWrite, EntityRankWrite, EntityWriteOp, StoredParent, apply_entity_ops,
};
pub use blob::{
    BlobHostHook, BlobId, BlobIndex, BlobMeta, BlobPort, EvictionClass, blob_id_from_sql,
    blob_meta_from_sql, evict_blobs, recover_pending, remove_blob,
};
pub use edge::{
    PayloadRewrite, TxIds, holds_claim_bytes, keeps_req_id, map_err, payload_high, payload_keys,
    payload_refs, persist_err, pins_alias, rewrite_payload,
};
pub use error::{DurabilityMode, StorageError};
pub use http_url::{http_origin, relative_path_ok, same_http_origin, url_bytes_ok};
pub use plan::{Migration, MigrationPlan, PlanError, USER_VERSION_LIMIT, plan};
pub use port::{
    EntityListRow, IdRead, IdWrite, LeaseAck, LeaseWrite, OutboxClaim, OutboxFail, OutboxInsert,
    OutboxPark, OutboxRow, OutboxState, PageScan, StoragePort, StorageTx, StoreRead,
};
pub use row::{
    IdRow, RemoteKey, RemoteShape, put_order_u64, put_u64, remote_shape, take_order_u64, take_u8,
    take_u16, take_u64,
};
pub use schema::{
    ACK_MARKER_MAX_BYTES, ACK_MARKER_SQL_V6, ALIAS_RETENTION, BEGIN_DEFERRED, BEGIN_IMMEDIATE,
    CLEAR_BLOB_PENDING_SQL, COUNT_ALIAS_SQL, COUNT_ENTITY_SQL, COUNT_FAILED_SQL, COUNT_OUTBOX_SQL,
    DELETE_BLOB_SQL, DELETE_ENTITY_SQL, DELETE_ID_SQL, DOMAIN_OUTBOX_SQL, EVICT_BLOB_PLAN_SQL,
    ID_ALIAS_SQL_V5, ID_HIGH_WATER_SQL, ID_MIGRATIONS, ID_TEXT_MAX_BYTES, INSERT_ALIAS_SQL,
    INSERT_ID_SQL, INSERT_OUTBOX_SQL, LIST_ALIAS_SQL, LIVE_OUTBOX_SQL, MARK_BLOB_PENDING_SQL,
    NEXT_ALIAS_ORD_SQL, NOTE_HIGH_WATER_SQL, OUTBOX_AGE_SQL, OUTBOX_CLAIM_SQL, OUTBOX_CLAIM_SQL_V4,
    OUTBOX_COMPLETE_SQL, OUTBOX_DEMOTE_PLAN_SQL, OUTBOX_DEMOTE_SQL, OUTBOX_DUE_LEASE_PLAN_SQL,
    OUTBOX_DUE_RETRY_PLAN_SQL, OUTBOX_EVICT_SQL, OUTBOX_FAIL_SQL, OUTBOX_FAILED_PLAN_SQL,
    OUTBOX_FAILED_SQL, OUTBOX_LEASE_SQL, OUTBOX_PARK_SQL, OUTBOX_PAYLOAD_SQL, OUTBOX_PROMOTE_SQL,
    OUTBOX_READY_PLAN_SQL, OUTBOX_READY_SQL, OUTBOX_RECOVER_SQL, OUTBOX_REQUEUE_SQL,
    OUTBOX_STATE_SQL, OUTBOX_WAITING_PLAN_SQL, OUTBOX_WAITING_SQL, OUTBOX_WAKE_SQL,
    PENDING_BLOB_SQL, PIN_OUTBOX_SQL, PRUNE_ALIAS_SQL, RETARGET_ALIAS_SQL, REWRITE_ROW_TARGET_SQL,
    REWRITE_WAITING_SQL, SCAN_BLOB_SQL, SCHEMA_VERSION, SCOPED_CHILDREN_SQL, SELECT_ACK_SQL,
    SELECT_ALIAS_SQL, SELECT_BLOB_SQL, SELECT_BY_LOCAL, SELECT_BY_REMOTE, SELECT_ENTITY_SQL,
    SELECT_OUTBOX_SQL, TOUCH_BLOB_SQL, UPSERT_ACK_SQL, UPSERT_BLOB_SQL, UPSERT_ENTITY_SQL,
    USER_VERSION_PRAGMA, WRITE_PAYLOAD_SQL, pragma_assign,
};
pub use schema_ack::{
    ACK_MARKER_RETENTION, COUNT_ACK_SQL, DELETE_ACK_SQL, LEASE_ACK_SQL, LIST_ACK_SQL,
    LIVE_OUTBOX_TARGET_SQL, RECLAIM_BOUND_ACK_SQL,
};
pub use schema_page::{
    PAGE_KIND_LATEST_SQL, PAGE_KIND_NEWER_SQL, PAGE_KIND_OLDER_SQL, PAGE_KIND_RANGE_SQL,
    PAGE_PARENT_LATEST_SQL, PAGE_PARENT_NEWER_SQL, PAGE_PARENT_OLDER_SQL, PAGE_PARENT_RANGE_SQL,
    SELECT_ENTITY_ORDER_SQL,
};
pub use schema_parent::{ENTITY_PARENT_SQL_V9, SELECT_ENTITY_PARENT_SQL, UPDATE_ENTITY_PARENT_SQL};
pub use schema_poll::{
    DELETE_POLL_URL_SQL, POLL_CURSOR_SQL_V7, POLL_URL_MAX_BYTES, SELECT_POLL_URL_SQL,
    UPSERT_POLL_URL_SQL,
};
pub use schema_rank::{
    ENTITY_RANK_SQL_V10, ENTITY_RANK_SQL_V11, LIST_ENTITY_KIND_SQL, LIST_ENTITY_KIND_STAMP_SQL,
    LIST_ENTITY_PARENT_SQL, LIST_ENTITY_PARENT_STAMP_SQL, SELECT_ENTITY_REV_BYTES_SQL,
    SELECT_ENTITY_REV_SQL,
};
pub use schema_upload::{
    COUNT_UPLOAD_SQL, DELETE_UPLOAD_SQL, INSERT_UPLOAD_SQL, LIST_UPLOAD_SQL, MAX_OUTBOX_SEQ_SQL,
    SELECT_UPLOAD_SQL, SET_OUTBOX_PARENT_SQL, UPDATE_UPLOAD_SQL, UPLOAD_CHUNK_BYTES,
    UPLOAD_JOB_CAP, UPLOAD_SQL_V8, UPLOAD_URL_MAX_BYTES,
};
pub use upload::{UploadInsert, UploadRow, UploadSql, offset_ok, upload_row_from_sql, url_ok};

#[cfg(test)]
mod blob_tests;
#[cfg(test)]
mod plan_tests;

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<StorageError>() == 12 && align_of::<StorageError>() == 4);
    assert!(size_of::<DurabilityMode>() == 1 && align_of::<DurabilityMode>() == 1);
    assert!(size_of::<PlanError>() == 12 && align_of::<PlanError>() == 4);
    assert!(size_of::<RemoteShape>() == 1 && align_of::<RemoteShape>() == 1);
    assert!(size_of::<crate::BlobId>() == 16 && align_of::<crate::BlobId>() == 8);
    assert!(size_of::<crate::EvictionClass>() == 1 && align_of::<crate::EvictionClass>() == 1);
    assert!(size_of::<crate::BlobMeta>() == 40 && align_of::<crate::BlobMeta>() == 8);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<UploadRow>() == 120 && align_of::<UploadRow>() == 8);
    assert!(size_of::<UploadInsert<'static>>() == 64 && align_of::<UploadInsert<'static>>() == 8);
    assert!(size_of::<UploadSql<'_>>() == 128 && align_of::<UploadSql<'_>>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<UploadRow>() == 96 && align_of::<UploadRow>() == 8);
    assert!(size_of::<UploadInsert<'static>>() == 56 && align_of::<UploadInsert<'static>>() == 8);
    assert!(size_of::<UploadSql<'_>>() == 96 && align_of::<UploadSql<'_>>() == 8);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<Migration>() == 24 && align_of::<Migration>() == 8);
    assert!(size_of::<MigrationPlan<'static>>() == 16 && align_of::<MigrationPlan<'static>>() == 8);
    assert!(size_of::<IdRow>() == 56 && align_of::<IdRow>() == 8);
    assert!(size_of::<RemoteKey>() == 48 && align_of::<RemoteKey>() == 8);
    assert!(size_of::<OutboxInsert<'static>>() == 40 && align_of::<OutboxInsert<'static>>() == 8);
    assert!(size_of::<OutboxRow>() == 56 && align_of::<OutboxRow>() == 8);
    assert!(size_of::<OutboxState>() == 88 && align_of::<OutboxState>() == 8);
    assert!(size_of::<OutboxFail>() == 40 && align_of::<OutboxFail>() == 8);
    assert!(size_of::<OutboxPark>() == 40 && align_of::<OutboxPark>() == 8);
    assert!(size_of::<OutboxClaim>() == 112 && align_of::<OutboxClaim>() == 8);
    assert!(size_of::<LeaseWrite>() == 1 && align_of::<LeaseWrite>() == 1);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<Migration>() == 12 && align_of::<Migration>() == 4);
    assert!(size_of::<MigrationPlan<'static>>() == 8 && align_of::<MigrationPlan<'static>>() == 4);
    assert!(size_of::<IdRow>() == 48 && align_of::<IdRow>() == 8);
    assert!(size_of::<RemoteKey>() == 40 && align_of::<RemoteKey>() == 8);
    assert!(size_of::<OutboxInsert<'static>>() == 32 && align_of::<OutboxInsert<'static>>() == 8);
    assert!(size_of::<OutboxRow>() == 48 && align_of::<OutboxRow>() == 8);
    assert!(size_of::<OutboxState>() == 88 && align_of::<OutboxState>() == 8);
    assert!(size_of::<OutboxFail>() == 40 && align_of::<OutboxFail>() == 8);
    assert!(size_of::<OutboxPark>() == 40 && align_of::<OutboxPark>() == 8);
    assert!(size_of::<OutboxClaim>() == 104 && align_of::<OutboxClaim>() == 8);
    assert!(size_of::<LeaseWrite>() == 1 && align_of::<LeaseWrite>() == 1);
};
