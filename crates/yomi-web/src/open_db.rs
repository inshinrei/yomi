use rusqlite::{Connection, OpenFlags};
use yomi_storage::{StorageError, USER_VERSION_LIMIT};

use crate::choice::{Backend, DB_NAME};
use crate::sql::{map_err, read_user_version};

fn open_flags() -> OpenFlags {
    OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
}

fn open_sahpool(flags: OpenFlags, vfs: &str) -> Result<Connection, StorageError> {
    #[cfg(feature = "encryption-sqlite3mc")]
    let owned = {
        let mut name = String::from("multipleciphers-");
        name.push_str(vfs);
        name
    };
    #[cfg(feature = "encryption-sqlite3mc")]
    let vfs = owned.as_str();
    Connection::open_with_flags_and_vfs(DB_NAME, flags, vfs).map_err(map_err)
}

pub(crate) fn open_connection(
    backend: Backend,
    vfs: &str,
    current: u32,
    key: Option<&[u8]>,
) -> Result<Connection, StorageError> {
    crate::choice::reject_disabled_key(key)?;
    let flags = open_flags();
    let conn = match backend {
        Backend::Sahpool => open_sahpool(flags, vfs)?,
        Backend::Memory => Connection::open_in_memory_with_flags(flags).map_err(map_err)?,
    };
    crate::cipher::apply_key(&conn, key)?;
    accept_version(read_user_version(&conn)?, current)?;
    apply_pragmas(&conn, backend)?;
    conn.set_prepared_statement_cache_capacity(4);
    Ok(conn)
}

fn accept_version(version: i64, current: u32) -> Result<(), StorageError> {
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

fn apply_pragmas(conn: &Connection, backend: Backend) -> Result<(), StorageError> {
    conn.execute_batch("PRAGMA busy_timeout = 5000")
        .map_err(map_err)?;
    conn.execute_batch("PRAGMA foreign_keys = ON")
        .map_err(map_err)?;
    conn.execute_batch(backend.synchronous_sql())
        .map_err(map_err)?;
    conn.execute_batch("PRAGMA cache_size = -4000")
        .map_err(map_err)?;
    let mode: String = conn
        .query_row(backend.journal_sql(), [], |row| row.get(0))
        .map_err(map_err)?;
    if !mode.eq_ignore_ascii_case(backend.journal_mode()) {
        return Err(StorageError::Io);
    }
    Ok(())
}
