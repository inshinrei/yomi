use crate::error::StorageError;

#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlobId(pub [u8; 16]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EvictionClass {
    Pinned = 0,
    Avatar = 1,
    MediaPreview = 2,
    FullMedia = 3,
    TempUpload = 4,
}

impl EvictionClass {
    pub fn from_code(code: i64) -> Result<Self, StorageError> {
        match code {
            0 => Ok(Self::Pinned),
            1 => Ok(Self::Avatar),
            2 => Ok(Self::MediaPreview),
            3 => Ok(Self::FullMedia),
            4 => Ok(Self::TempUpload),
            _ => Err(StorageError::Corrupt),
        }
    }

    pub fn code(self) -> i64 {
        self as u8 as i64
    }

    pub fn pinned(self) -> bool {
        matches!(self, Self::Pinned)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlobMeta {
    pub id: BlobId,
    pub byte_len: u64,
    pub class: EvictionClass,
    pub last_access_ms: u64,
}

impl BlobMeta {
    pub fn sqlite_ready(&self) -> Result<(), StorageError> {
        if self.byte_len > i64::MAX as u64 || self.last_access_ms > i64::MAX as u64 {
            return Err(StorageError::Constraint);
        }
        Ok(())
    }
}

pub trait BlobPort {
    fn put_stream_handle(&mut self, meta: BlobMeta) -> Result<(), StorageError>;
    fn stat(&self, id: BlobId) -> Option<BlobMeta>;
    fn evict_to_budget(&mut self, max_bytes: u64) -> usize;
    fn remove(&mut self, id: BlobId) -> Result<(), StorageError>;
}

pub trait BlobHostHook {
    fn delete_blob(&mut self, id: BlobId) -> Result<(), StorageError>;
}

pub fn blob_id_from_sql(bytes: &[u8]) -> Result<BlobId, StorageError> {
    let raw: [u8; 16] = bytes.try_into().map_err(|_| StorageError::Corrupt)?;
    Ok(BlobId(raw))
}

pub fn blob_meta_from_sql(
    id: &[u8],
    byte_len: i64,
    class: i64,
    last_access_ms: i64,
) -> Result<BlobMeta, StorageError> {
    if byte_len < 0 || last_access_ms < 0 {
        return Err(StorageError::Corrupt);
    }
    Ok(BlobMeta {
        id: blob_id_from_sql(id)?,
        byte_len: byte_len as u64,
        class: EvictionClass::from_code(class)?,
        last_access_ms: last_access_ms as u64,
    })
}

pub fn tracked_bytes(entries: &[BlobMeta]) -> u64 {
    let mut total = 0u64;
    for entry in entries {
        total = total.saturating_add(entry.byte_len);
    }
    total
}

pub fn eviction_before(left: &BlobMeta, right: &BlobMeta) -> bool {
    match right.class.code().cmp(&left.class.code()) {
        core::cmp::Ordering::Less => true,
        core::cmp::Ordering::Greater => false,
        core::cmp::Ordering::Equal => match left.last_access_ms.cmp(&right.last_access_ms) {
            core::cmp::Ordering::Less => true,
            core::cmp::Ordering::Greater => false,
            core::cmp::Ordering::Equal => left.id.0 < right.id.0,
        },
    }
}

pub fn next_eviction(entries: &[BlobMeta], max_bytes: u64) -> Option<BlobId> {
    if tracked_bytes(entries) <= max_bytes {
        return None;
    }
    let mut best: Option<&BlobMeta> = None;
    for entry in entries {
        if entry.class.pinned() {
            continue;
        }
        best = Some(match best {
            None => entry,
            Some(current) if eviction_before(entry, current) => entry,
            Some(current) => current,
        });
    }
    best.map(|entry| entry.id)
}
