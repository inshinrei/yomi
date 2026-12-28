use std::path::Path;

use rusqlite::Connection;
use yomi_storage::{
    BEGIN_DEFERRED, BEGIN_IMMEDIATE, DurabilityMode, Migration, MigrationPlan, PlanError,
    StorageError, StoragePort, USER_VERSION_LIMIT, plan, pragma_assign,
};

use super::open;
use super::sql::{Reader, Writer, map_err, read_user_version};

pub struct NativeStore {
    conn: Option<Connection>,
}

impl NativeStore {
    pub fn open(path: &Path, current: u32) -> Result<Self, StorageError> {
        let conn = open::open_connection(path, current)?;
        Ok(Self { conn: Some(conn) })
    }

    pub fn sqlite_version(&self) -> Result<String, StorageError> {
        let conn = self.conn.as_ref().ok_or(StorageError::Closed)?;
        conn.query_row("SELECT sqlite_version()", [], |row| row.get(0))
            .map_err(map_err)
    }

    /// Pages in the WAL before a passive checkpoint. `open` leaves the
    /// default of 1000. `0` pauses that checkpoint; `quiesce` still truncates.
    pub fn set_wal_autocheckpoint(&self, pages: u32) -> Result<(), StorageError> {
        let conn = self.conn.as_ref().ok_or(StorageError::Closed)?;
        let sql = pragma_assign("wal_autocheckpoint", u64::from(pages));
        conn.execute_batch(&sql).map_err(map_err)
    }

    /// Copy committed WAL frames back into the database without truncating
    /// the log file, so later commits overwrite that space.
    pub fn wal_checkpoint_passive(&self) -> Result<(), StorageError> {
        let conn = self.conn.as_ref().ok_or(StorageError::Closed)?;
        let busy: i64 = conn
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| row.get(0))
            .map_err(map_err)?;
        if busy == 0 {
            Ok(())
        } else {
            Err(StorageError::BusyTimeout)
        }
    }

    #[cfg(test)]
    pub(crate) fn connection(&self) -> Result<&Connection, StorageError> {
        self.conn.as_ref().ok_or(StorageError::Closed)
    }
}

impl StoragePort for NativeStore {
    fn durability_mode(&self) -> DurabilityMode {
        DurabilityMode::Persistent
    }

    fn run_migrations(&mut self, current: u32, steps: &[Migration]) -> Result<(), StorageError> {
        let Some(conn) = self.conn.as_ref() else {
            return Err(StorageError::Closed);
        };
        let version = read_user_version(conn)?;
        let disk = match u32::try_from(version) {
            Ok(disk) if (0..=i64::from(USER_VERSION_LIMIT)).contains(&version) => disk,
            _ => return Err(StorageError::Corrupt),
        };
        match plan(disk, current, steps).map_err(map_plan)? {
            MigrationPlan::Current => Ok(()),
            MigrationPlan::Apply(apply) => {
                for step in apply {
                    apply_step(conn, step)?;
                }
                Ok(())
            }
        }
    }

    fn write_tx<R>(
        &mut self,
        body: impl FnOnce(&mut dyn yomi_storage::IdWrite) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let Some(conn) = self.conn.as_ref() else {
            return Err(StorageError::Closed);
        };
        in_tx(conn, BEGIN_IMMEDIATE, || {
            let mut writer = Writer::prepare(conn)?;
            body(&mut writer)
        })
    }

    fn read_tx<R>(
        &self,
        body: impl FnOnce(&dyn yomi_storage::IdRead) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let Some(conn) = self.conn.as_ref() else {
            return Err(StorageError::Closed);
        };
        in_tx(conn, BEGIN_DEFERRED, || {
            let reader = Reader::prepare(conn)?;
            body(&reader)
        })
    }

    fn quiesce(&mut self, deadline_ms: u64) -> Result<(), StorageError> {
        if self.conn.is_none() {
            return Ok(());
        }
        let cap = u64::min(deadline_ms, u64::from(USER_VERSION_LIMIT));
        let timeout = pragma_assign("busy_timeout", cap);
        let mut checkpoint = Ok(());
        if let Some(conn) = self.conn.as_ref() {
            if let Err(err) = conn.execute_batch(&timeout) {
                checkpoint = Err(map_err(err));
            }
            if checkpoint.is_ok() {
                checkpoint = match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    row.get::<_, i64>(0)
                }) {
                    Ok(0) => Ok(()),
                    Ok(_) => Err(StorageError::BusyTimeout),
                    Err(err) => Err(map_err(err)),
                };
            }
        }
        let Some(conn) = self.conn.take() else {
            return Err(StorageError::Io);
        };
        let closed = match conn.close() {
            Ok(()) => Ok(()),
            Err((conn, _)) => {
                drop(conn);
                Err(StorageError::Io)
            }
        };
        closed.and(checkpoint)
    }
}

fn map_plan(err: PlanError) -> StorageError {
    match err {
        PlanError::TooNew { disk, supported } => StorageError::SchemaTooNew { disk, supported },
        PlanError::Invalid => StorageError::Io,
    }
}

fn apply_step(conn: &Connection, step: &Migration) -> Result<(), StorageError> {
    let version = pragma_assign("user_version", u64::from(step.version));
    in_tx(conn, BEGIN_IMMEDIATE, || {
        conn.execute_batch(step.sql).map_err(map_err)?;
        conn.execute_batch(&version).map_err(map_err)?;
        Ok(())
    })
}

fn in_tx<R>(
    conn: &Connection,
    begin: &str,
    body: impl FnOnce() -> Result<R, StorageError>,
) -> Result<R, StorageError> {
    conn.execute_batch(begin).map_err(map_err)?;
    let mut guard = TxGuard { conn, open: true };
    let result = body();
    finish(conn, &mut guard, result)
}

fn finish<R>(
    conn: &Connection,
    guard: &mut TxGuard<'_>,
    result: Result<R, StorageError>,
) -> Result<R, StorageError> {
    match result {
        Ok(value) => match conn.execute_batch("COMMIT") {
            Ok(()) => {
                guard.open = false;
                Ok(value)
            }
            Err(err) => {
                if conn.execute_batch("ROLLBACK").is_ok() {
                    guard.open = false;
                }
                Err(map_err(err))
            }
        },
        Err(err) => {
            if conn.execute_batch("ROLLBACK").is_ok() {
                guard.open = false;
            }
            Err(err)
        }
    }
}

struct TxGuard<'a> {
    conn: &'a Connection,
    open: bool,
}

impl Drop for TxGuard<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }
}
