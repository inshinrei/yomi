use compact_str::CompactString;
use yomi_id::EntityKey;
use yomi_storage::{BlobId, UPLOAD_CHUNK_BYTES};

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

/// Durable upload job. `uploaded_offset` is the last server-acked offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadJob {
    pub upload_id: u64,
    pub parent_barrier: EntityKey,
    pub blob: BlobId,
    pub total_bytes: u64,
    pub chunk_bytes: u32,
    pub uploaded_offset: u64,
    pub upload_url: Option<CompactString>,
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
    Unknown,
    Storage,
}

pub(crate) const UPLOAD_REQ_BASE: u64 = 1 << 48;

pub(crate) fn req_id_for(upload_id: u64) -> u64 {
    UPLOAD_REQ_BASE.saturating_add(upload_id)
}

pub(crate) fn upload_id_of(req_id: u64) -> Option<u64> {
    req_id.checked_sub(UPLOAD_REQ_BASE).filter(|id| *id != 0)
}
