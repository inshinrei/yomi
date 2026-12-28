use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};
use yomi_storage::{StorageError, USER_VERSION_LIMIT};

use super::sql::{map_err, read_user_version};
use super::version;

pub(crate) fn open_connection(path: &Path, current: u32) -> Result<Connection, StorageError> {
    if current > USER_VERSION_LIMIT {
        return Err(StorageError::Io);
    }
    if path.as_os_str().is_empty() || path.as_os_str().as_bytes() == b":memory:" {
        return Err(StorageError::Io);
    }
    let conn = match version::committed_user_version(path)? {
        None => open_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )?,
        Some(version) => {
            accept(version, current)?;
            let conn = open_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            accept(read_user_version(&conn)?, current)?;
            conn
        }
    };
    conn.set_prepared_statement_cache_capacity(4);
    apply_pragmas(&conn)?;
    Ok(conn)
}

fn open_flags(path: &Path, flags: OpenFlags) -> Result<Connection, StorageError> {
    Connection::open_with_flags(path, flags).map_err(|_| StorageError::Io)
}

fn accept(version: i64, current: u32) -> Result<(), StorageError> {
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
    // 1000 frames is the default autocheckpoint. At 4096 bytes a frame, that
    // commit copies about 4 MiB and exceeds the 4 ms write budget. 512-byte
    // pages keep the default threshold and fit the copy in the budget.
    // Takes effect only before the database file is created.
    conn.execute_batch("PRAGMA page_size = 512")
        .map_err(map_err)?;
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
