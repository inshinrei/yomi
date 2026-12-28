use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use yomi_storage::{
    BlobHostHook, BlobId, BlobMeta, BlobPort, DELETE_BLOB_SQL, ID_MIGRATIONS, NEXT_BLOB_EVICT_SQL,
    SCHEMA_VERSION, SELECT_BLOB_SQL, SUM_BLOB_BYTES_SQL, StorageError, StoragePort,
    UPSERT_BLOB_SQL, blob_id_from_sql, blob_meta_from_sql,
};

use super::sql::{map_err, map_row_err};
use super::store::NativeStore;

pub struct NativeBlobStore<H> {
    conn: Option<Connection>,
    pub(crate) hook: H,
}

impl<H: BlobHostHook> NativeBlobStore<H> {
    pub fn open(path: &Path, hook: H) -> Result<Self, StorageError> {
        Self::open_with_key(path, hook, None)
    }

    pub fn open_with_key(path: &Path, hook: H, key: Option<&[u8]>) -> Result<Self, StorageError> {
        let mut store = NativeStore::open_with_key(path, SCHEMA_VERSION, key)?;
        store.run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)?;
        Ok(Self {
            conn: Some(store.into_connection()?),
            hook,
        })
    }

    fn conn(&self) -> Result<&Connection, StorageError> {
        self.conn.as_ref().ok_or(StorageError::Closed)
    }

    #[cfg(test)]
    pub(crate) fn connection(&self) -> Result<&Connection, StorageError> {
        self.conn()
    }

    fn total_bytes(&self) -> Result<u64, StorageError> {
        let total: i64 = self
            .conn()?
            .query_row(SUM_BLOB_BYTES_SQL, [], |row| row.get(0))
            .map_err(map_err)?;
        if total < 0 {
            return Err(StorageError::Corrupt);
        }
        Ok(total as u64)
    }

    fn next_candidate(&self) -> Result<Option<BlobId>, StorageError> {
        let found = self
            .conn()?
            .query_row(NEXT_BLOB_EVICT_SQL, [], |row| row.get::<_, Vec<u8>>(0))
            .optional()
            .map_err(map_row_err)?;
        match found {
            None => Ok(None),
            Some(bytes) => Ok(Some(blob_id_from_sql(&bytes)?)),
        }
    }

    fn drop_row(&mut self, id: BlobId) -> Result<(), StorageError> {
        self.conn()?
            .execute(DELETE_BLOB_SQL, params![&id.0[..]])
            .map_err(map_err)?;
        Ok(())
    }
}

impl<H: BlobHostHook> BlobPort for NativeBlobStore<H> {
    fn put_stream_handle(&mut self, meta: BlobMeta) -> Result<(), StorageError> {
        meta.sqlite_ready()?;
        self.conn()?
            .execute(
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

    fn stat(&self, id: BlobId) -> Option<BlobMeta> {
        let conn = self.conn.as_ref()?;
        let found = conn
            .query_row(SELECT_BLOB_SQL, params![&id.0[..]], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .optional()
            .ok()??;
        blob_meta_from_sql(&found.0, found.1, found.2, found.3).ok()
    }

    fn evict_to_budget(&mut self, max_bytes: u64) -> usize {
        let mut evicted = 0usize;
        loop {
            let Ok(total) = self.total_bytes() else {
                return evicted;
            };
            if total <= max_bytes {
                return evicted;
            }
            let Ok(Some(id)) = self.next_candidate() else {
                return evicted;
            };
            if self.hook.delete_blob(id).is_err() {
                return evicted;
            }
            if self.drop_row(id).is_err() {
                return evicted;
            }
            evicted = evicted.saturating_add(1);
        }
    }

    fn remove(&mut self, id: BlobId) -> Result<(), StorageError> {
        if self.stat(id).is_none() {
            self.conn()?;
            return Ok(());
        }
        self.hook.delete_blob(id)?;
        self.drop_row(id)
    }
}
