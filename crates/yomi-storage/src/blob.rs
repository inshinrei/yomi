use alloc::vec::Vec;

use yomi_prim::Counter;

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
    fn stat(&self, id: BlobId) -> Result<Option<BlobMeta>, StorageError>;
    fn touch(&mut self, id: BlobId, accessed_ms: u64) -> Result<bool, StorageError>;
    /// Evicts eligible blobs until tracked bytes are at most `max_bytes`.
    ///
    /// A hook failure leaves that candidate in place and continues with later
    /// candidates. After the pass, the first hook error is returned. Successful
    /// evictions from that pass stay deleted.
    fn evict_to_budget(&mut self, max_bytes: u64) -> Result<usize, StorageError>;
    fn remove(&mut self, id: BlobId) -> Result<(), StorageError>;
    fn blob_count(&self, counter: Counter) -> u64;
}

pub trait BlobHostHook {
    /// Delete the host object for `id`.
    ///
    /// Deleting a blob that is already missing MUST succeed with `Ok(())`.
    fn delete_blob(&mut self, id: BlobId) -> Result<(), StorageError>;
}

pub trait BlobIndex {
    fn upsert_blob(&mut self, meta: BlobMeta) -> Result<(), StorageError>;
    fn blob_meta(&self, id: BlobId) -> Result<Option<BlobMeta>, StorageError>;
    fn touch_blob(&mut self, id: BlobId, accessed_ms: u64) -> Result<bool, StorageError>;
    fn mark_blob_pending(&mut self, id: BlobId) -> Result<bool, StorageError>;
    fn clear_blob_pending(&mut self, id: BlobId) -> Result<(), StorageError>;
    fn delete_blob_row(&mut self, id: BlobId) -> Result<(), StorageError>;
    fn pending_blob_ids(&self, out: &mut Vec<BlobId>) -> Result<(), StorageError>;
    fn scan_blobs(
        &self,
        total: &mut u128,
        candidates: &mut Vec<(BlobId, u64)>,
    ) -> Result<(), StorageError>;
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

pub fn recover_pending<I: BlobIndex, H: BlobHostHook>(
    index: &mut I,
    hook: &mut H,
) -> Result<(), StorageError> {
    let mut ids = Vec::new();
    index.pending_blob_ids(&mut ids)?;
    for id in ids {
        hook.delete_blob(id)?;
        index.delete_blob_row(id)?;
    }
    Ok(())
}

pub fn remove_blob<I: BlobIndex, H: BlobHostHook>(
    index: &mut I,
    hook: &mut H,
    id: BlobId,
) -> Result<(), StorageError> {
    if index.blob_meta(id)?.is_none() {
        return Ok(());
    }
    if !index.mark_blob_pending(id)? {
        return Ok(());
    }
    if let Err(err) = hook.delete_blob(id) {
        index.clear_blob_pending(id)?;
        return Err(err);
    }
    index.delete_blob_row(id)
}

pub fn evict_blobs<I: BlobIndex, H: BlobHostHook>(
    index: &mut I,
    hook: &mut H,
    max_bytes: u64,
    evictions: &mut u64,
) -> Result<usize, StorageError> {
    let mut total = 0u128;
    let mut candidates = Vec::new();
    index.scan_blobs(&mut total, &mut candidates)?;
    let budget = u128::from(max_bytes);
    if total <= budget {
        return Ok(0);
    }
    let mut evicted = 0usize;
    let mut first_err = None;
    for (id, len) in candidates {
        if total <= budget {
            break;
        }
        if !index.mark_blob_pending(id)? {
            continue;
        }
        if let Err(err) = hook.delete_blob(id) {
            index.clear_blob_pending(id)?;
            if first_err.is_none() {
                first_err = Some(err);
            }
            continue;
        }
        index.delete_blob_row(id)?;
        total = total.saturating_sub(u128::from(len));
        evicted = evicted.saturating_add(1);
        *evictions = evictions.saturating_add(1);
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(evicted),
    }
}

#[cfg(test)]
pub(crate) fn tracked_bytes(entries: &[BlobMeta]) -> u128 {
    let mut total = 0u128;
    for entry in entries {
        total = total.saturating_add(u128::from(entry.byte_len));
    }
    total
}

#[cfg(test)]
pub(crate) fn next_eviction(entries: &[BlobMeta], max_bytes: u64) -> Option<BlobId> {
    if tracked_bytes(entries) <= u128::from(max_bytes) {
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

#[cfg(test)]
fn eviction_before(left: &BlobMeta, right: &BlobMeta) -> bool {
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
