use alloc::string::String;

use crate::blob::BlobId;
use crate::error::StorageError;
use crate::schema_upload::{UPLOAD_CHUNK_BYTES, UPLOAD_URL_MAX_BYTES};

/// Durable upload job. `acked_offset` is the last server-acknowledged offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadRow {
    pub upload_id: u64,
    pub parent_kind: u16,
    pub parent_local: u64,
    pub blob: BlobId,
    pub total_bytes: u64,
    pub chunk_bytes: u32,
    pub acked_offset: u64,
    pub upload_url: Option<String>,
    pub create_url: String,
    pub created_at_ms: u64,
    pub after_seq: u64,
}

/// Insert payload for a new upload. Offset starts at 0; URL is unset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadInsert<'a> {
    pub parent_kind: u16,
    pub parent_local: u64,
    pub blob: BlobId,
    pub total_bytes: u64,
    pub chunk_bytes: u32,
    pub create_url: &'a str,
    pub now_ms: u64,
}

impl UploadInsert<'_> {
    pub fn sqlite_ready(&self) -> Result<(), StorageError> {
        if self.total_bytes == 0
            || self.total_bytes > i64::MAX as u64
            || self.now_ms > i64::MAX as u64
        {
            return Err(StorageError::Constraint);
        }
        if self.chunk_bytes == 0 || self.chunk_bytes > UPLOAD_CHUNK_BYTES {
            return Err(StorageError::Constraint);
        }
        url_ok(self.create_url)
    }
}

pub fn url_ok(url: &str) -> Result<(), StorageError> {
    if url.len() > UPLOAD_URL_MAX_BYTES || !crate::http_url::url_bytes_ok(url) {
        return Err(StorageError::Constraint);
    }
    if crate::http_url::relative_path_ok(url) || crate::http_url::http_origin(url).is_some() {
        Ok(())
    } else {
        Err(StorageError::Constraint)
    }
}

pub fn offset_ok(offset: u64, total: u64) -> Result<(), StorageError> {
    if offset > total || offset > i64::MAX as u64 {
        Err(StorageError::Constraint)
    } else {
        Ok(())
    }
}

/// Raw SQLite columns for one upload row.
pub struct UploadSql<'a> {
    pub upload_id: i64,
    pub parent_kind: i64,
    pub parent_local: i64,
    pub blob: &'a [u8],
    pub total_bytes: i64,
    pub chunk_bytes: i64,
    pub acked_offset: i64,
    pub upload_url: Option<String>,
    pub create_url: String,
    pub created_at_ms: i64,
    pub after_seq: i64,
}

pub fn upload_row_from_sql(raw: UploadSql<'_>) -> Result<UploadRow, StorageError> {
    let UploadSql {
        upload_id,
        parent_kind,
        parent_local,
        blob,
        total_bytes,
        chunk_bytes,
        acked_offset,
        upload_url,
        create_url,
        created_at_ms,
        after_seq,
    } = raw;
    if upload_id <= 0
        || !(0..=65535).contains(&parent_kind)
        || parent_local < 0
        || total_bytes < 1
        || chunk_bytes < 1
        || acked_offset < 0
        || created_at_ms < 0
        || after_seq < 0
        || acked_offset > total_bytes
    {
        return Err(StorageError::Corrupt);
    }
    let chunk = u32::try_from(chunk_bytes).map_err(|_| StorageError::Corrupt)?;
    if chunk > UPLOAD_CHUNK_BYTES {
        return Err(StorageError::Corrupt);
    }
    if let Some(url) = upload_url.as_deref() {
        url_ok(url).map_err(|_| StorageError::Corrupt)?;
    }
    url_ok(&create_url).map_err(|_| StorageError::Corrupt)?;
    Ok(UploadRow {
        upload_id: upload_id as u64,
        parent_kind: parent_kind as u16,
        parent_local: parent_local as u64,
        blob: crate::blob_id_from_sql(blob)?,
        total_bytes: total_bytes as u64,
        chunk_bytes: chunk,
        acked_offset: acked_offset as u64,
        upload_url,
        create_url,
        created_at_ms: created_at_ms as u64,
        after_seq: after_seq as u64,
    })
}
