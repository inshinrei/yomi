use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;

use rusqlite::Connection;
use yomi_storage::{
    BEGIN_DEFERRED, BEGIN_IMMEDIATE, DurabilityMode, Migration, MigrationPlan, PlanError,
    StorageError, StoragePort, USER_VERSION_LIMIT, plan, pragma_assign,
};

use crate::choice::{Backend, Intent, OpenRequest, Probe, select};
use crate::open_db::open_connection;
use crate::probe::{Pool, PoolOpen, probe_pool};
use crate::sql::{Reader, Writer, map_err, read_user_version};

thread_local! {
    static LIVE: Cell<bool> = const { Cell::new(false) };
}

struct LiveGuard;

impl LiveGuard {
    fn acquire() -> Result<Self, StorageError> {
        LIVE.with(|live| {
            if live.replace(true) {
                Err(StorageError::BusyTimeout)
            } else {
                Ok(Self)
            }
        })
    }
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        LIVE.with(|live| live.set(false));
    }
}

pub struct WebStore {
    guard: Option<LiveGuard>,
    pool: Option<Pool>,
    conn: Option<Connection>,
    backend: Backend,
    blob_evictions: u64,
    _thread: PhantomData<Rc<()>>,
}

impl WebStore {
    pub async fn open(request: &OpenRequest) -> Result<Self, StorageError> {
        Self::open_probed(request, None, None).await
    }

    pub async fn open_with_key(
        request: &OpenRequest,
        key: Option<&[u8]>,
    ) -> Result<Self, StorageError> {
        Self::open_probed(request, None, key).await
    }

    pub(crate) async fn open_probed(
        request: &OpenRequest,
        injected: Option<Probe>,
        key: Option<&[u8]>,
    ) -> Result<Self, StorageError> {
        let guard = LiveGuard::acquire()?;
        let (backend, pool) = choose(request, injected).await?;
        let vfs = request.profile().vfs_name();
        let conn = match open_connection(backend, &vfs, request.current(), key) {
            Ok(conn) => conn,
            Err(err) => {
                drop(pool);
                return Err(err);
            }
        };
        Ok(Self {
            guard: Some(guard),
            pool,
            conn: Some(conn),
            backend,
            blob_evictions: 0,
            _thread: PhantomData,
        })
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

    pub fn crash_close(&mut self) -> Result<(), StorageError> {
        let Some(conn) = self.conn.take() else {
            return Err(StorageError::Closed);
        };
        drop(conn);
        Ok(())
    }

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
    ) -> Result<crate::blob::WebBlobs<'a, H>, StorageError> {
        crate::blob::WebBlobs::attach(self, hook)
    }

    fn shutdown(&mut self, deadline_ms: u64) -> Result<(), StorageError> {
        let timed = self.apply_timeout(deadline_ms);
        let closed = self.close_conn();
        let paused = self.pause_pool();
        self.guard.take();
        timed.and(closed).and(paused)
    }

    fn apply_timeout(&self, deadline_ms: u64) -> Result<(), StorageError> {
        let Some(conn) = self.conn.as_ref() else {
            return Ok(());
        };
        let cap = u64::min(deadline_ms, i32::MAX as u64);
        let sql = pragma_assign("busy_timeout", cap);
        conn.execute_batch(&sql).map_err(map_err)
    }

    fn close_conn(&mut self) -> Result<(), StorageError> {
        let Some(conn) = self.conn.take() else {
            return Ok(());
        };
        match conn.close() {
            Ok(()) => Ok(()),
            Err((conn, _)) => {
                drop(conn);
                Err(StorageError::Io)
            }
        }
    }

    fn pause_pool(&mut self) -> Result<(), StorageError> {
        let Some(pool) = self.pool.take() else {
            return Ok(());
        };
        let paused = pool.pause();
        drop(pool);
        paused
    }
}

impl Drop for WebStore {
    fn drop(&mut self) {
        let _ = self.shutdown(0);
    }
}

async fn choose(
    request: &OpenRequest,
    injected: Option<Probe>,
) -> Result<(Backend, Option<Pool>), StorageError> {
    let (probe, pool) = match request.intent() {
        Intent::Ephemeral | Intent::OpfsWl => (Probe::NotRequired, None),
        Intent::SahpoolOrEphemeral | Intent::SahpoolOnly => match injected {
            Some(Probe::Failed(fail)) => (Probe::Failed(fail), None),
            Some(Probe::Ready | Probe::NotRequired) => return Err(StorageError::Io),
            None => match probe_pool(request.profile()).await? {
                PoolOpen::Ready(pool) => (Probe::Ready, Some(pool)),
                PoolOpen::Failed(fail) => (Probe::Failed(fail), None),
            },
        },
    };
    match select(request, probe) {
        Ok(Backend::Sahpool) => Ok((Backend::Sahpool, pool)),
        Ok(backend) => {
            drop(pool);
            Ok((backend, None))
        }
        Err(refusal) => {
            drop(pool);
            Err(refusal.storage_error())
        }
    }
}

impl StoragePort for WebStore {
    fn durability_mode(&self) -> DurabilityMode {
        self.backend.durability()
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
        self.shutdown(deadline_ms)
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
