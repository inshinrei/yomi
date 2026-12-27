use std::cell::RefCell;

use rusqlite::{CachedStatement, Connection, OptionalExtension, Statement, params};
use yomi_storage::{IdRead, IdRow, IdWrite, RemoteKey, RemoteShape, StorageError};

pub(crate) const SELECT_BY_LOCAL: &str = "\
SELECT shape, parent_kind, parent_local, remote_int, remote_text
FROM id_map
WHERE kind = ?1 AND local = ?2";

pub(crate) const SELECT_BY_REMOTE: &str = "\
SELECT local
FROM id_map
WHERE kind = ?1
    AND shape = ?2
    AND parent_kind = ?3
    AND parent_local = ?4
    AND remote_int = ?5
    AND remote_text = ?6";

const INSERT_SQL: &str = "\
INSERT INTO id_map (
    kind, local, shape, parent_kind, parent_local, remote_int, remote_text
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";

const DELETE_SQL: &str = "DELETE FROM id_map WHERE kind = ?1 AND local = ?2";

pub(crate) fn map_err(err: rusqlite::Error) -> StorageError {
    match err {
        rusqlite::Error::SqliteFailure(code, _) => map_code(code.extended_code.get()),
        _ => StorageError::Io,
    }
}

fn map_code(extended: i32) -> StorageError {
    match extended & 0xff {
        rusqlite::ffi::SQLITE_BUSY | rusqlite::ffi::SQLITE_LOCKED => StorageError::BusyTimeout,
        rusqlite::ffi::SQLITE_FULL => StorageError::QuotaExceeded,
        rusqlite::ffi::SQLITE_CONSTRAINT => StorageError::Constraint,
        rusqlite::ffi::SQLITE_CORRUPT | rusqlite::ffi::SQLITE_NOTADB => StorageError::Corrupt,
        _ => StorageError::Io,
    }
}

fn map_row_err(err: rusqlite::Error) -> StorageError {
    match err {
        rusqlite::Error::FromSqlConversionFailure(..) | rusqlite::Error::InvalidColumnType(..) => {
            StorageError::Corrupt
        }
        other => map_err(other),
    }
}

pub(crate) fn read_user_version(conn: &Connection) -> Result<i64, StorageError> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(map_err)
}

pub(crate) fn put_u64(value: u64) -> i64 {
    value as i64
}

pub(crate) fn take_u64(value: i64) -> u64 {
    value as u64
}

pub(crate) fn pragma_assign(name: &str, value: u64) -> String {
    let mut sql = String::from("PRAGMA ");
    sql.push_str(name);
    sql.push_str(" = ");
    push_digits(&mut sql, value);
    sql
}

fn push_digits(out: &mut String, mut value: u64) {
    let mut digits = [0u8; 20];
    let mut index = digits.len();
    loop {
        index -= 1;
        digits[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    while index < digits.len() {
        out.push(char::from(digits[index]));
        index += 1;
    }
}

struct RawRow {
    shape: i64,
    parent_kind: i64,
    parent_local: i64,
    remote_int: i64,
    remote_text: String,
}

fn fetch_local(
    stmt: &mut Statement<'_>,
    kind: u16,
    local: u64,
) -> Result<Option<IdRow>, StorageError> {
    let found = stmt
        .query_row(params![i64::from(kind), put_u64(local)], |row| {
            Ok(RawRow {
                shape: row.get(0)?,
                parent_kind: row.get(1)?,
                parent_local: row.get(2)?,
                remote_int: row.get(3)?,
                remote_text: row.get(4)?,
            })
        })
        .optional()
        .map_err(map_row_err)?;
    match found {
        None => Ok(None),
        Some(raw) => Ok(Some(raw.into_row(kind, local)?)),
    }
}

fn fetch_remote(stmt: &mut Statement<'_>, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
    key.canonical()?;
    let found = stmt
        .query_row(
            params![
                i64::from(key.kind),
                i64::from(key.shape as u8),
                i64::from(key.parent_kind),
                put_u64(key.parent_local),
                key.remote_int,
                key.remote_text.as_str(),
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(map_row_err)?;
    Ok(found.map(take_u64))
}

impl RawRow {
    fn into_row(self, kind: u16, local: u64) -> Result<IdRow, StorageError> {
        let shape = match self.shape {
            1 => RemoteShape::Int64,
            2 => RemoteShape::Text,
            3 => RemoteShape::Scoped,
            _ => return Err(StorageError::Corrupt),
        };
        let parent_kind = u16::try_from(self.parent_kind).map_err(|_| StorageError::Corrupt)?;
        let row = IdRow {
            kind,
            local,
            shape,
            parent_kind,
            parent_local: take_u64(self.parent_local),
            remote_int: self.remote_int,
            remote_text: self.remote_text,
        };
        row.canonical().map_err(|_| StorageError::Corrupt)?;
        Ok(row)
    }
}

pub(crate) struct Reader<'conn> {
    local: RefCell<CachedStatement<'conn>>,
    remote: RefCell<CachedStatement<'conn>>,
}

impl<'conn> Reader<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self, StorageError> {
        Ok(Self {
            local: RefCell::new(conn.prepare_cached(SELECT_BY_LOCAL).map_err(map_err)?),
            remote: RefCell::new(conn.prepare_cached(SELECT_BY_REMOTE).map_err(map_err)?),
        })
    }
}

impl IdRead for Reader<'_> {
    fn id_by_local(&self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError> {
        let mut stmt = self.local.try_borrow_mut().map_err(|_| StorageError::Io)?;
        fetch_local(&mut stmt, kind, local)
    }

    fn id_by_remote(&self, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        let mut stmt = self.remote.try_borrow_mut().map_err(|_| StorageError::Io)?;
        fetch_remote(&mut stmt, key)
    }
}

pub(crate) struct Writer<'conn> {
    local: CachedStatement<'conn>,
    remote: CachedStatement<'conn>,
    insert: CachedStatement<'conn>,
    delete: CachedStatement<'conn>,
}

impl<'conn> Writer<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self, StorageError> {
        Ok(Self {
            local: conn.prepare_cached(SELECT_BY_LOCAL).map_err(map_err)?,
            remote: conn.prepare_cached(SELECT_BY_REMOTE).map_err(map_err)?,
            insert: conn.prepare_cached(INSERT_SQL).map_err(map_err)?,
            delete: conn.prepare_cached(DELETE_SQL).map_err(map_err)?,
        })
    }
}

impl IdWrite for Writer<'_> {
    fn insert_id(&mut self, row: &IdRow) -> Result<(), StorageError> {
        row.canonical()?;
        self.insert
            .execute(params![
                i64::from(row.kind),
                put_u64(row.local),
                i64::from(row.shape as u8),
                i64::from(row.parent_kind),
                put_u64(row.parent_local),
                row.remote_int,
                row.remote_text.as_str(),
            ])
            .map_err(map_err)?;
        Ok(())
    }

    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        let removed = self
            .delete
            .execute(params![i64::from(kind), put_u64(local)])
            .map_err(map_err)?;
        Ok(removed > 0)
    }

    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError> {
        fetch_local(&mut self.local, kind, local)
    }

    fn id_by_remote(&mut self, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        fetch_remote(&mut self.remote, key)
    }
}
