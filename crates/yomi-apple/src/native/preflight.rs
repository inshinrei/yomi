use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{Connection, OpenFlags};
use yomi_storage::StorageError;

use super::cipher;
use super::open::accept;
use super::sql::read_user_version;
use super::version;

static NEXT: AtomicU64 = AtomicU64::new(1);

pub(crate) fn accept_opaque(
    path: &Path,
    current: u32,
    key: Option<&[u8]>,
) -> Result<(), StorageError> {
    let snap = Snapshot::capture(path)?;
    let conn = Connection::open_with_flags(snap.db(), OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|_| StorageError::Io)?;
    cipher::apply_key(&conn, key)?;
    let version = read_user_version(&conn)?;
    drop(conn);
    drop(snap);
    accept(version, current)
}

struct Snapshot {
    dir: PathBuf,
    db: PathBuf,
}

impl Snapshot {
    #[allow(clippy::disallowed_methods)]
    fn capture(path: &Path) -> Result<Self, StorageError> {
        let dir = scratch_dir()?;
        let db = dir.join("db");
        let snap = Self { dir, db };
        copy_required(path, snap.db())?;
        copy_optional(&version::with_suffix(path, "-wal"), &snap.with_tail("-wal"))?;
        copy_optional(&version::with_suffix(path, "-shm"), &snap.with_tail("-shm"))?;
        copy_optional(
            &version::with_suffix(path, "-journal"),
            &snap.with_tail("-journal"),
        )?;
        Ok(snap)
    }

    fn db(&self) -> &Path {
        &self.db
    }

    fn with_tail(&self, tail: &str) -> PathBuf {
        version::with_suffix(&self.db, tail)
    }
}

impl Drop for Snapshot {
    #[allow(clippy::disallowed_methods)]
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[allow(clippy::disallowed_methods)]
fn scratch_dir() -> Result<PathBuf, StorageError> {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut dir = std::env::temp_dir();
    dir.push(format!("yomi-preflight-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).map_err(|_| StorageError::Io)?;
    Ok(dir)
}

#[allow(clippy::disallowed_methods)]
fn copy_required(from: &Path, to: &Path) -> Result<(), StorageError> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|_| StorageError::Io)
}

#[allow(clippy::disallowed_methods)]
fn copy_optional(from: &Path, to: &Path) -> Result<(), StorageError> {
    match std::fs::copy(from, to) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(StorageError::Io),
    }
}
