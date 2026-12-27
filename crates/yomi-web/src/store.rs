use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;

use rusqlite::Connection;
use yomi_storage::{
    DurabilityMode, Migration, MigrationPlan, PlanError, StorageError, StoragePort,
    USER_VERSION_LIMIT, plan,
};

use crate::choice::{Backend, Intent, OpenRequest, Probe, Refusal, select};
use crate::open_db::open_connection;
use crate::probe::probe_pool;
use crate::sql::{Reader, Writer, map_err, pragma_assign, read_user_version};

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
    conn: Option<Connection>,
    backend: Backend,
    _thread: PhantomData<Rc<()>>,
}

impl WebStore {
    pub async fn open(request: &OpenRequest) -> Result<Self, StorageError> {
        Self::open_probed(request, None).await
    }

    pub async fn open_probed(
        request: &OpenRequest,
        injected: Option<Probe>,
    ) -> Result<Self, StorageError> {
        let guard = LiveGuard::acquire()?;
        let backend = choose(request, injected).await?;
        let conn = open_connection(backend, request.current())?;
        Ok(Self {
            guard: Some(guard),
            conn: Some(conn),
            backend,
            _thread: PhantomData,
        })
    }
}

async fn choose(request: &OpenRequest, injected: Option<Probe>) -> Result<Backend, StorageError> {
    let probe = match request.intent() {
        Intent::Ephemeral | Intent::OpfsWl => Probe::NotRequired,
        Intent::SahpoolOrEphemeral | Intent::SahpoolOnly => match injected {
            Some(Probe::Failed(fail)) => Probe::Failed(fail),
            Some(Probe::Ready | Probe::NotRequired) => return Err(StorageError::Io),
            None => probe_pool(request.profile()).await?,
        },
    };
    select(request, probe).map_err(Refusal::storage_error)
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
        body: impl FnOnce(&mut dyn yomi_storage::IdWrite) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let Some(conn) = self.conn.as_ref() else {
            return Err(StorageError::Closed);
        };
        in_tx(conn, "BEGIN IMMEDIATE", || {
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
        in_tx(conn, "BEGIN DEFERRED", || {
            let reader = Reader::prepare(conn)?;
            body(&reader)
        })
    }

    fn quiesce(&mut self, _deadline_ms: u64) -> Result<(), StorageError> {
        self.guard.take();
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
}

fn map_plan(err: PlanError) -> StorageError {
    match err {
        PlanError::TooNew { disk, supported } => StorageError::SchemaTooNew { disk, supported },
        PlanError::Invalid => StorageError::Io,
    }
}

fn apply_step(conn: &Connection, step: &Migration) -> Result<(), StorageError> {
    let version = pragma_assign("user_version", u64::from(step.version));
    in_tx(conn, "BEGIN IMMEDIATE", || {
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
