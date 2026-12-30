use rusqlite::{Connection, OptionalExtension, params};
use yomi_storage::{
    DELETE_POLL_URL_SQL, POLL_URL_MAX_BYTES, SELECT_POLL_URL_SQL, StorageError, UPSERT_POLL_URL_SQL,
};

use crate::sql::{map_err, map_row_err};

pub(crate) fn put_poll_url(conn: &Connection, url: &str) -> Result<(), StorageError> {
    if url.is_empty() || url.len() > POLL_URL_MAX_BYTES {
        return Err(StorageError::Constraint);
    }
    conn.prepare_cached(UPSERT_POLL_URL_SQL)
        .map_err(map_err)?
        .execute(params![url])
        .map_err(map_err)?;
    Ok(())
}

pub(crate) fn poll_url(conn: &Connection) -> Result<Option<String>, StorageError> {
    conn.prepare_cached(SELECT_POLL_URL_SQL)
        .map_err(map_err)?
        .query_row([], |row| row.get(0))
        .optional()
        .map_err(map_row_err)
}

pub(crate) fn clear_poll_url(conn: &Connection) -> Result<(), StorageError> {
    conn.prepare_cached(DELETE_POLL_URL_SQL)
        .map_err(map_err)?
        .execute([])
        .map_err(map_err)?;
    Ok(())
}
