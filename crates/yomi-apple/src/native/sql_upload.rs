use rusqlite::{Connection, OptionalExtension, params};
use yomi_storage::{
    COUNT_UPLOAD_PARENT_SQL, COUNT_UPLOAD_SQL, DELETE_BARRIER_SQL, DELETE_UPLOAD_SQL,
    INSERT_BARRIER_SQL, INSERT_UPLOAD_SQL, LIST_UPLOAD_SQL, SELECT_BARRIER_SQL, SELECT_UPLOAD_SQL,
    StorageError, UPDATE_UPLOAD_SQL, UPLOAD_JOB_CAP, UploadInsert, UploadRow, UploadSql, offset_ok,
    put_u64, upload_row_from_sql, url_ok,
};

use super::sql::{map_err, map_row_err};

pub(crate) fn insert_upload(
    conn: &Connection,
    row: &UploadInsert<'_>,
) -> Result<u64, StorageError> {
    row.sqlite_ready()?;
    let count: i64 = conn
        .prepare_cached(COUNT_UPLOAD_SQL)
        .map_err(map_err)?
        .query_row([], |r| r.get(0))
        .map_err(map_row_err)?;
    if count < 0 || count as usize >= UPLOAD_JOB_CAP {
        return Err(StorageError::Constraint);
    }
    conn.prepare_cached(INSERT_UPLOAD_SQL)
        .map_err(map_err)?
        .execute(params![
            i64::from(row.parent_kind),
            put_u64(row.parent_local),
            row.blob.0.as_slice(),
            put_u64(row.total_bytes),
            i64::from(row.chunk_bytes),
            row.create_url,
            put_u64(row.now_ms),
        ])
        .map_err(map_err)?;
    let id = conn.last_insert_rowid();
    if id <= 0 {
        return Err(StorageError::Corrupt);
    }
    raise_send_barrier(conn, row.parent_kind, row.parent_local)?;
    Ok(id as u64)
}

pub(crate) fn upload_row(
    conn: &Connection,
    upload_id: u64,
) -> Result<Option<UploadRow>, StorageError> {
    conn.prepare_cached(SELECT_UPLOAD_SQL)
        .map_err(map_err)?
        .query_row(params![put_u64(upload_id)], map_upload)
        .optional()
        .map_err(map_row_err)?
        .map(finish_upload)
        .transpose()
}

pub(crate) fn active_uploads(conn: &Connection) -> Result<Vec<UploadRow>, StorageError> {
    let mut stmt = conn.prepare_cached(LIST_UPLOAD_SQL).map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        out.push(finish_upload(map_upload(row).map_err(map_row_err)?)?);
    }
    Ok(out)
}

pub(crate) fn ack_upload(
    conn: &Connection,
    upload_id: u64,
    acked_offset: u64,
    upload_url: Option<&str>,
) -> Result<(), StorageError> {
    let Some(current) = upload_row(conn, upload_id)? else {
        return Err(StorageError::Constraint);
    };
    offset_ok(acked_offset, current.total_bytes)?;
    if let Some(url) = upload_url {
        url_ok(url)?;
    }
    let url = upload_url.or(current.upload_url.as_deref());
    let changed = conn
        .prepare_cached(UPDATE_UPLOAD_SQL)
        .map_err(map_err)?
        .execute(params![put_u64(upload_id), put_u64(acked_offset), url])
        .map_err(map_err)?;
    if changed == 0 {
        return Err(StorageError::Constraint);
    }
    Ok(())
}

pub(crate) fn delete_upload(
    conn: &Connection,
    upload_id: u64,
) -> Result<Option<UploadRow>, StorageError> {
    let Some(row) = upload_row(conn, upload_id)? else {
        return Ok(None);
    };
    conn.prepare_cached(DELETE_UPLOAD_SQL)
        .map_err(map_err)?
        .execute(params![put_u64(upload_id)])
        .map_err(map_err)?;
    if upload_count_for_parent(conn, row.parent_kind, row.parent_local)? == 0 {
        clear_send_barrier(conn, row.parent_kind, row.parent_local)?;
    }
    Ok(Some(row))
}

pub(crate) fn raise_send_barrier(
    conn: &Connection,
    parent_kind: u16,
    parent_local: u64,
) -> Result<(), StorageError> {
    conn.prepare_cached(INSERT_BARRIER_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(parent_kind), put_u64(parent_local)])
        .map_err(map_err)?;
    Ok(())
}

pub(crate) fn clear_send_barrier(
    conn: &Connection,
    parent_kind: u16,
    parent_local: u64,
) -> Result<(), StorageError> {
    conn.prepare_cached(DELETE_BARRIER_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(parent_kind), put_u64(parent_local)])
        .map_err(map_err)?;
    Ok(())
}

pub(crate) fn send_barrier_held(
    conn: &Connection,
    parent_kind: u16,
    parent_local: u64,
) -> Result<bool, StorageError> {
    let found: Option<i64> = conn
        .prepare_cached(SELECT_BARRIER_SQL)
        .map_err(map_err)?
        .query_row(
            params![i64::from(parent_kind), put_u64(parent_local)],
            |row| row.get(0),
        )
        .optional()
        .map_err(map_row_err)?;
    Ok(found.is_some())
}

pub(crate) fn upload_count_for_parent(
    conn: &Connection,
    parent_kind: u16,
    parent_local: u64,
) -> Result<u64, StorageError> {
    let count: i64 = conn
        .prepare_cached(COUNT_UPLOAD_PARENT_SQL)
        .map_err(map_err)?
        .query_row(
            params![i64::from(parent_kind), put_u64(parent_local)],
            |row| row.get(0),
        )
        .map_err(map_row_err)?;
    u64::try_from(count).map_err(|_| StorageError::Corrupt)
}

type RawUpload = (
    i64,
    i64,
    i64,
    Vec<u8>,
    i64,
    i64,
    i64,
    Option<String>,
    String,
    i64,
);

fn map_upload(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawUpload> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
    ))
}

fn finish_upload(raw: RawUpload) -> Result<UploadRow, StorageError> {
    upload_row_from_sql(UploadSql {
        upload_id: raw.0,
        parent_kind: raw.1,
        parent_local: raw.2,
        blob: &raw.3,
        total_bytes: raw.4,
        chunk_bytes: raw.5,
        acked_offset: raw.6,
        upload_url: raw.7,
        create_url: raw.8,
        created_at_ms: raw.9,
    })
}
