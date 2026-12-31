use compact_str::CompactString;
use yomi_id::EntityKey;
use yomi_storage::{BlobId, UPLOAD_CHUNK_BYTES};

use crate::types::NetError;

/// Clamped upload knobs. Chunk size stays at most 1 MiB minus 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadConfig {
    pub chunk_bytes: u32,
    pub job_cap: u8,
}

impl UploadConfig {
    pub const DEFAULT: Self = Self {
        chunk_bytes: UPLOAD_CHUNK_BYTES,
        job_cap: 32,
    };

    pub(crate) fn clamped(self) -> Self {
        Self {
            chunk_bytes: self.chunk_bytes.clamp(1, UPLOAD_CHUNK_BYTES),
            job_cap: self.job_cap.clamp(1, 32),
        }
    }
}

/// Caller-supplied upload. `create_url` is a session path or absolute URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadSpec {
    pub parent: EntityKey,
    pub blob: BlobId,
    pub total_bytes: u64,
    pub chunk_bytes: u32,
    pub create_url: CompactString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UploadEnd {
    Complete = 0,
    Failed = 1,
    Cancelled = 2,
}

/// Terminal upload result reported to the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadFinish {
    pub upload_id: u64,
    pub parent: EntityKey,
    pub kind: UploadEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadError {
    Full,
    Url,
    Empty,
    Storage,
    Net(NetError),
}

/// Upload attempts use req ids at or above this value. App submits are rejected.
pub const UPLOAD_REQ_BASE: u64 = 1 << 63;

pub(crate) const NO_PROGRESS_LIMIT: u8 = 3;
