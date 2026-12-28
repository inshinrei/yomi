use rusqlite::{Connection, OptionalExtension, Row, params};
use yomi_prim::Counter;
use yomi_storage::{
    BlobHostHook, BlobId, BlobIndex, BlobMeta, BlobPort, CLEAR_BLOB_PENDING_SQL, DELETE_BLOB_SQL,
    MARK_BLOB_PENDING_SQL, PENDING_BLOB_SQL, SCAN_BLOB_SQL, SELECT_BLOB_SQL, StorageError,
    TOUCH_BLOB_SQL, UPSERT_BLOB_SQL, blob_id_from_sql, blob_meta_from_sql, evict_blobs,
    recover_pending, remove_blob,
};

use super::sql::{map_err, map_row_err};
use super::store::NativeStore;

pub struct NativeBlobs<'a, H> {
    store: &'a mut NativeStore,
    hook: &'a mut H,
}

impl<'a, H: BlobHostHook> NativeBlobs<'a, H> {
    pub(crate) fn attach(
        store: &'a mut NativeStore,
        hook: &'a mut H,
    ) -> Result<Self, StorageError> {
        let blobs = Self { store, hook };
        let mut index = ConnIndex {
            conn: blobs.store.connection()?,
        };
        recover_pending(&mut index, blobs.hook)?;
        Ok(blobs)
    }
}

impl<H: BlobHostHook> BlobPort for NativeBlobs<'_, H> {
    fn put_stream_handle(&mut self, meta: BlobMeta) -> Result<(), StorageError> {
        meta.sqlite_ready()?;
        upsert(self.store.connection()?, meta)
    }

    fn stat(&self, id: BlobId) -> Result<Option<BlobMeta>, StorageError> {
        select_meta(self.store.connection()?, id)
    }

    fn touch(&mut self, id: BlobId, accessed_ms: u64) -> Result<bool, StorageError> {
        if accessed_ms > i64::MAX as u64 {
            return Err(StorageError::Constraint);
        }
        touch(self.store.connection()?, id, accessed_ms)
    }

    fn evict_to_budget(&mut self, max_bytes: u64) -> Result<usize, StorageError> {
        let (conn, evictions) = self.store.blob_parts()?;
        let mut index = ConnIndex { conn };
        evict_blobs(&mut index, self.hook, max_bytes, evictions)
    }

    fn remove(&mut self, id: BlobId) -> Result<(), StorageError> {
        let mut index = ConnIndex {
            conn: self.store.connection()?,
        };
        remove_blob(&mut index, self.hook, id)
    }

    fn blob_count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::BlobEvictions => self.store.blob_evictions(),
            _ => 0,
        }
    }
}

struct ConnIndex<'a> {
    conn: &'a Connection,
}

impl BlobIndex for ConnIndex<'_> {
    fn upsert_blob(&mut self, meta: BlobMeta) -> Result<(), StorageError> {
        upsert(self.conn, meta)
    }

    fn blob_meta(&self, id: BlobId) -> Result<Option<BlobMeta>, StorageError> {
        select_meta(self.conn, id)
    }

    fn touch_blob(&mut self, id: BlobId, accessed_ms: u64) -> Result<bool, StorageError> {
        touch(self.conn, id, accessed_ms)
    }

    fn mark_blob_pending(&mut self, id: BlobId) -> Result<bool, StorageError> {
        mark_pending(self.conn, id)
    }

    fn clear_blob_pending(&mut self, id: BlobId) -> Result<(), StorageError> {
        clear_pending(self.conn, id)
    }

    fn delete_blob_row(&mut self, id: BlobId) -> Result<(), StorageError> {
        delete_row(self.conn, id)
    }

    fn pending_blob_ids(&self, out: &mut Vec<BlobId>) -> Result<(), StorageError> {
        pending_ids(self.conn, out)
    }

    fn scan_blobs(
        &self,
        total: &mut u128,
        candidates: &mut Vec<(BlobId, u64)>,
    ) -> Result<(), StorageError> {
        scan(self.conn, total, candidates)
    }
}

fn upsert(conn: &Connection, meta: BlobMeta) -> Result<(), StorageError> {
    conn.execute(
        UPSERT_BLOB_SQL,
        params![
            &meta.id.0[..],
            meta.byte_len as i64,
            meta.class.code(),
            meta.last_access_ms as i64
        ],
    )
    .map_err(map_err)?;
    Ok(())
}

fn select_meta(conn: &Connection, id: BlobId) -> Result<Option<BlobMeta>, StorageError> {
    let found = conn
        .query_row(SELECT_BLOB_SQL, params![&id.0[..]], read_meta)
        .optional()
        .map_err(map_row_err)?;
    match found {
        None => Ok(None),
        Some(meta) => Ok(Some(meta?)),
    }
}

fn touch(conn: &Connection, id: BlobId, accessed_ms: u64) -> Result<bool, StorageError> {
    let changed = conn
        .execute(TOUCH_BLOB_SQL, params![&id.0[..], accessed_ms as i64])
        .map_err(map_err)?;
    Ok(changed > 0)
}

fn mark_pending(conn: &Connection, id: BlobId) -> Result<bool, StorageError> {
    let changed = conn
        .execute(MARK_BLOB_PENDING_SQL, params![&id.0[..]])
        .map_err(map_err)?;
    Ok(changed > 0)
}

fn clear_pending(conn: &Connection, id: BlobId) -> Result<(), StorageError> {
    conn.execute(CLEAR_BLOB_PENDING_SQL, params![&id.0[..]])
        .map_err(map_err)?;
    Ok(())
}

fn delete_row(conn: &Connection, id: BlobId) -> Result<(), StorageError> {
    conn.execute(DELETE_BLOB_SQL, params![&id.0[..]])
        .map_err(map_err)?;
    Ok(())
}

fn pending_ids(conn: &Connection, out: &mut Vec<BlobId>) -> Result<(), StorageError> {
    let mut stmt = conn.prepare(PENDING_BLOB_SQL).map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    while let Some(row) = rows.next().map_err(map_err)? {
        out.push(read_id(row, 0)?);
    }
    Ok(())
}

fn scan(
    conn: &Connection,
    total: &mut u128,
    candidates: &mut Vec<(BlobId, u64)>,
) -> Result<(), StorageError> {
    let mut stmt = conn.prepare(SCAN_BLOB_SQL).map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    while let Some(row) = rows.next().map_err(map_err)? {
        let id = read_id(row, 0)?;
        let byte_len = row.get::<_, i64>(1).map_err(map_row_err)?;
        let class = row.get::<_, i64>(2).map_err(map_row_err)?;
        if byte_len < 0 {
            return Err(StorageError::Corrupt);
        }
        let len = byte_len as u64;
        *total = total.saturating_add(u128::from(len));
        if class != 0 {
            candidates.push((id, len));
        }
    }
    Ok(())
}

fn read_meta(row: &Row<'_>) -> rusqlite::Result<Result<BlobMeta, StorageError>> {
    let id = match row.get_ref(0)?.as_blob() {
        Ok(bytes) => bytes,
        Err(_) => return Ok(Err(StorageError::Corrupt)),
    };
    Ok(blob_meta_from_sql(
        id,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
    ))
}

fn read_id(row: &Row<'_>, idx: usize) -> Result<BlobId, StorageError> {
    let bytes = row
        .get_ref(idx)
        .map_err(map_row_err)?
        .as_blob()
        .map_err(|_| StorageError::Corrupt)?;
    blob_id_from_sql(bytes)
}
