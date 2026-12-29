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
    blob_evictions: u64,
}

impl NativeStore {
    pub fn open(path: &Path, current: u32) -> Result<Self, StorageError> {
        Self::open_with_key(path, current, None)
    }

    pub fn open_with_key(
        path: &Path,
        current: u32,
        key: Option<&[u8]>,
    ) -> Result<Self, StorageError> {
        let conn = open::open_connection(path, current, key)?;
        Ok(Self {
            conn: Some(conn),
            blob_evictions: 0,
        })
    }

    pub fn sqlite_version(&self) -> Result<String, StorageError> {
        let conn = self.conn.as_ref().ok_or(StorageError::Closed)?;
        conn.query_row("SELECT sqlite_version()", [], |row| row.get(0))
            .map_err(map_err)
    }

    pub(crate) fn connection(&self) -> Result<&Connection, StorageError> {
        self.conn.as_ref().ok_or(StorageError::Closed)
    }

    pub(crate) fn blob_evictions(&self) -> u64 {
        self.blob_evictions
    }

    pub(crate) fn blob_parts(&mut self) -> Result<(&Connection, &mut u64), StorageError> {
        let conn = self.conn.as_ref().ok_or(StorageError::Closed)?;
        Ok((conn, &mut self.blob_evictions))
    }

    /// Close the connection while a write may still be uncommitted.
    ///
    /// SQLite rolls the open transaction back on the next open, matching
    /// crash recovery. The store is [`StorageError::Closed`] afterwards.
    #[cfg(feature = "crash-harness")]
    pub fn crash_close(&mut self) -> Result<(), StorageError> {
        let Some(conn) = self.conn.take() else {
            return Err(StorageError::Closed);
        };
        drop(conn);
        Ok(())
    }

    /// `BEGIN IMMEDIATE`, run `body`, then [`crash_close`] without `COMMIT`.
    #[cfg(feature = "crash-harness")]
    pub fn crash_before_commit<R>(
        &mut self,
        body: impl FnOnce(&mut dyn yomi_storage::StorageTx) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let result = {
            let Some(conn) = self.conn.as_ref() else {
                return Err(StorageError::Closed);
            };
            conn.execute_batch(BEGIN_IMMEDIATE).map_err(map_err)?;
            let mut writer = Writer::prepare(conn)?;
            body(&mut writer)
        };
        let closed = self.crash_close();
        match result {
            Err(err) => Err(err),
            Ok(value) => {
                closed?;
                Ok(value)
            }
        }
    }

    pub fn blobs<'a, H: yomi_storage::BlobHostHook>(
        &'a mut self,
        hook: &'a mut H,
    ) -> Result<super::blob::NativeBlobs<'a, H>, StorageError> {
        super::blob::NativeBlobs::attach(self, hook)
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
        body: impl FnOnce(&mut dyn yomi_storage::StorageTx) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let Some(conn) = self.conn.as_ref() else {
            return Err(StorageError::Closed);
        };
        in_tx(conn, BEGIN_IMMEDIATE, || {
            let mut writer = Writer::prepare(conn)?;
            let result = body(&mut writer)?;
            writer.flush_high()?;
            Ok(result)
        })
    }

    fn read_tx<R>(
        &self,
        body: impl FnOnce(&dyn yomi_storage::StoreRead) -> Result<R, StorageError>,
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
        let cap = u64::min(deadline_ms, i32::MAX as u64);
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

fn backfill_payload_high(conn: &Connection) -> Result<(), StorageError> {
    let mut stmt = conn
        .prepare(yomi_storage::OUTBOX_PAYLOAD_SQL)
        .map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut high = 0u64;
    while let Some(row) = rows.next().map_err(map_err)? {
        let payload: Vec<u8> = row.get(0).map_err(map_err)?;
        high = high.max(yomi_storage::payload_high(&payload)?);
    }
    drop(rows);
    drop(stmt);
    conn.execute(
        yomi_storage::NOTE_HIGH_WATER_SQL,
        rusqlite::params![yomi_storage::put_u64(high)],
    )
    .map_err(map_err)?;
    Ok(())
}

fn apply_step(conn: &Connection, step: &Migration) -> Result<(), StorageError> {
    let version = pragma_assign("user_version", u64::from(step.version));
    in_tx(conn, BEGIN_IMMEDIATE, || {
        conn.execute_batch(step.sql).map_err(map_err)?;
        if step.version == 5 {
            backfill_payload_high(conn)?;
        }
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
