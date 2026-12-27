use std::path::Path;

use rusqlite::Connection;
use yomi_storage::{
    DurabilityMode, Migration, MigrationPlan, PlanError, StorageError, StoragePort,
    USER_VERSION_LIMIT, plan,
};

use super::open;
use super::sql::{Reader, Writer, map_err, pragma_assign, read_user_version};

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
        in_immediate(conn, || {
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
        let reader = Reader::prepare(conn)?;
        body(&reader)
    }

    fn quiesce(&mut self, deadline_ms: u64) -> Result<(), StorageError> {
        if self.conn.is_none() {
            return Ok(());
        }
        let cap = u64::min(deadline_ms, u64::from(USER_VERSION_LIMIT));
        let timeout = pragma_assign("busy_timeout", cap);
        if let Some(conn) = self.conn.as_ref() {
            let _ = conn.execute_batch(&timeout);
            let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                let _: i64 = row.get(0)?;
                let _: i64 = row.get(1)?;
                let _: i64 = row.get(2)?;
                Ok(())
            });
        }
        let Some(conn) = self.conn.take() else {
            return Err(StorageError::Io);
        };
        match conn.close() {
            Ok(()) => Ok(()),
            Err((conn, _)) => {
                drop(conn);
                Err(StorageError::Io)
            }
        }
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
    in_immediate(conn, || {
        conn.execute_batch(step.sql).map_err(|_| StorageError::Io)?;
        conn.execute_batch(&version).map_err(|_| StorageError::Io)?;
        Ok(())
    })
    .map_err(|_| StorageError::Io)
}

fn in_immediate<R>(
    conn: &Connection,
    body: impl FnOnce() -> Result<R, StorageError>,
) -> Result<R, StorageError> {
    conn.execute_batch("BEGIN IMMEDIATE").map_err(map_err)?;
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
