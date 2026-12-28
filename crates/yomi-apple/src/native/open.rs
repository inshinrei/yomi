use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};
use yomi_storage::{StorageError, USER_VERSION_LIMIT};

use super::cipher;
use super::sql::{map_err, read_user_version};
use super::version;

pub(crate) fn open_connection(
    path: &Path,
    current: u32,
    key: Option<&[u8]>,
) -> Result<Connection, StorageError> {
    if current > USER_VERSION_LIMIT {
        return Err(StorageError::Io);
    }
    if path.as_os_str().is_empty() || path.as_os_str().as_bytes() == b":memory:" {
        return Err(StorageError::Io);
    }
    cipher::reject_disabled_key(key)?;
    let flags = match version::disk_state(path)? {
        version::DiskState::Empty => return Err(StorageError::Io),
        version::DiskState::Plain(version) => {
            accept(version, current)?;
            OpenFlags::SQLITE_OPEN_READ_WRITE
        }
        version::DiskState::Opaque => {
            if !cfg!(feature = "encryption-sqlite3mc") {
                return Err(StorageError::Corrupt);
            }
            super::preflight::accept_opaque(path, current, key)?;
            OpenFlags::SQLITE_OPEN_READ_WRITE
        }
        version::DiskState::Missing => {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
        }
    };
    let conn = open_flags(path, flags)?;
    cipher::apply_key(&conn, key)?;
    accept(read_user_version(&conn)?, current)?;
    conn.set_prepared_statement_cache_capacity(4);
    apply_pragmas(&conn)?;
    Ok(conn)
}

fn open_flags(path: &Path, flags: OpenFlags) -> Result<Connection, StorageError> {
    Connection::open_with_flags(path, flags).map_err(|_| StorageError::Io)
}

pub(crate) fn accept(version: i64, current: u32) -> Result<(), StorageError> {
    if !(0..=i64::from(USER_VERSION_LIMIT)).contains(&version) {
        return Err(StorageError::Corrupt);
    }
    let disk = u32::try_from(version).map_err(|_| StorageError::Corrupt)?;
    if disk > current {
        return Err(StorageError::SchemaTooNew {
            disk,
            supported: current,
        });
    }
    Ok(())
}

fn apply_pragmas(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch("PRAGMA busy_timeout = 5000")
        .map_err(map_err)?;
    conn.execute_batch("PRAGMA foreign_keys = ON")
        .map_err(map_err)?;
    conn.execute_batch("PRAGMA synchronous = NORMAL")
        .map_err(map_err)?;
    conn.execute_batch("PRAGMA cache_size = -4000")
        .map_err(map_err)?;
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .map_err(map_err)?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(StorageError::Io);
    }
    Ok(())
}
