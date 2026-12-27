use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use yomi_storage::{StorageError, USER_VERSION_LIMIT};

use super::sql::{map_err, read_user_version};

pub(crate) fn open_connection(path: &Path, current: u32) -> Result<Connection, StorageError> {
    if current > USER_VERSION_LIMIT {
        return Err(StorageError::Io);
    }
    if path.as_os_str().is_empty() || path.as_os_str().as_bytes() == b":memory:" {
        return Err(StorageError::Io);
    }
    let conn = match probe_version(path)? {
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
    apply_pragmas(&conn)?;
    Ok(conn)
}

fn probe_version(path: &Path) -> Result<Option<i64>, StorageError> {
    let sidecar = sidecar_present(path);
    let opened = if sidecar {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
    } else {
        let uri = file_uri(path);
        Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )
    };
    let conn = match opened {
        Ok(conn) => conn,
        Err(err) if cant_open(&err) && !path_exists(path) => return Ok(None),
        Err(_) => return Err(StorageError::Io),
    };
    if sidecar {
        conn.execute_batch("PRAGMA query_only = ON")
            .map_err(map_err)?;
    }
    let version = read_user_version(&conn)?;
    drop(conn);
    Ok(Some(version))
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

fn cant_open(err: &rusqlite::Error) -> bool {
    let rusqlite::Error::SqliteFailure(code, _) = err else {
        return false;
    };
    let extended = code.extended_code.get();
    extended == 526 || extended & 0xff == rusqlite::ffi::SQLITE_CANTOPEN
}

#[allow(clippy::disallowed_methods)]
fn sidecar_present(path: &Path) -> bool {
    let wal = with_suffix(path, "-wal");
    let shm = with_suffix(path, "-shm");
    !matches!(
        (std::fs::exists(&wal), std::fs::exists(&shm)),
        (Ok(false), Ok(false))
    )
}

#[allow(clippy::disallowed_methods)]
fn path_exists(path: &Path) -> bool {
    matches!(std::fs::exists(path), Ok(true))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(suffix.as_bytes());
    PathBuf::from(OsStr::from_bytes(&bytes))
}

fn file_uri(path: &Path) -> String {
    let mut out = String::from("file:");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(hex(byte >> 4));
            out.push(hex(byte & 0xf));
        }
    }
    out.push_str("?mode=ro&immutable=1");
    out
}

fn hex(nibble: u8) -> char {
    let nibble = nibble & 0xf;
    if nibble < 10 {
        char::from(b'0' + nibble)
    } else {
        char::from(b'A' + (nibble - 10))
    }
}
