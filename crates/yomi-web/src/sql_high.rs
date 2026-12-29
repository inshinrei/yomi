use rusqlite::{Connection, OptionalExtension, params};
use yomi_storage::{
    COUNT_ALIAS_SQL, ID_HIGH_WATER_SQL, OLDEST_ALIAS_SQL, SELECT_ALIAS_SQL, StorageError, put_u64,
    take_u64,
};

use crate::sql::{map_err, map_row_err};

pub(crate) fn fetch_high_water(conn: &Connection) -> Result<u64, StorageError> {
    let found: i64 = conn
        .prepare_cached(ID_HIGH_WATER_SQL)
        .map_err(map_err)?
        .query_row([], |row| row.get(0))
        .map_err(map_row_err)?;
    Ok(take_u64(found))
}

pub(crate) fn fetch_alias_count(conn: &Connection) -> Result<u64, StorageError> {
    let found: i64 = conn
        .query_row(COUNT_ALIAS_SQL, [], |row| row.get(0))
        .map_err(map_row_err)?;
    Ok(take_u64(found))
}

pub(crate) fn fetch_oldest_alias(conn: &Connection) -> Result<Option<(u16, u64)>, StorageError> {
    conn.query_row(OLDEST_ALIAS_SQL, [], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
    })
    .optional()
    .map_err(map_row_err)
    .map(|found| found.map(|(kind, dropped)| (u16::try_from(kind).unwrap_or(0), take_u64(dropped))))
}

pub(crate) fn fetch_alias(
    conn: &Connection,
    kind: u16,
    dropped: u64,
) -> Result<Option<u64>, StorageError> {
    conn.prepare_cached(SELECT_ALIAS_SQL)
        .map_err(map_err)?
        .query_row(params![i64::from(kind), put_u64(dropped)], |row| {
            row.get::<_, i64>(0)
        })
        .optional()
        .map_err(map_row_err)
        .map(|found| found.map(take_u64))
}
