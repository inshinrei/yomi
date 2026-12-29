use std::cell::RefCell;
use std::vec::Vec;

use rusqlite::{CachedStatement, Connection, OptionalExtension, Statement, params};
use yomi_storage::{
    COUNT_ALIAS_SQL, DELETE_ID_SQL, ID_HIGH_WATER_SQL, INSERT_ALIAS_SQL, INSERT_ID_SQL, IdRead,
    IdRow, IdWrite, LeaseWrite, OLDEST_ALIAS_SQL, OutboxClaim, OutboxFail, OutboxInsert,
    OutboxPark, OutboxRow, OutboxState, RETARGET_ALIAS_SQL, RemoteKey, SELECT_ALIAS_SQL,
    SELECT_BY_LOCAL, SELECT_BY_REMOTE, StorageError, StorageTx, StoreRead, USER_VERSION_PRAGMA,
    put_u64, remote_shape, take_u64,
};

use crate::outbox::{OutboxRead, OutboxWrite};
use crate::rows::{DomainRead, DomainWrite};

use crate::choice::map_sqlite_code;

pub(crate) fn map_err(err: rusqlite::Error) -> StorageError {
    match err {
        rusqlite::Error::SqliteFailure(code, _) => map_sqlite_code(code.extended_code.get()),
        _ => StorageError::Io,
    }
}

pub(crate) fn map_row_err(err: rusqlite::Error) -> StorageError {
    match err {
        rusqlite::Error::FromSqlConversionFailure(..) | rusqlite::Error::InvalidColumnType(..) => {
            StorageError::Corrupt
        }
        other => map_err(other),
    }
}

pub(crate) fn read_user_version(conn: &Connection) -> Result<i64, StorageError> {
    conn.query_row(USER_VERSION_PRAGMA, [], |row| row.get(0))
        .map_err(map_err)
}

struct RawRow {
    shape: i64,
    parent_kind: i64,
    parent_local: i64,
    remote_int: i64,
    remote_text: String,
}

fn fetch_local(
    stmt: &mut Statement<'_>,
    kind: u16,
    local: u64,
) -> Result<Option<IdRow>, StorageError> {
    let found = stmt
        .query_row(params![i64::from(kind), put_u64(local)], |row| {
            Ok(RawRow {
                shape: row.get(0)?,
                parent_kind: row.get(1)?,
                parent_local: row.get(2)?,
                remote_int: row.get(3)?,
                remote_text: row.get(4)?,
            })
        })
        .optional()
        .map_err(map_row_err)?;
    match found {
        None => Ok(None),
        Some(raw) => Ok(Some(raw.into_row(kind, local)?)),
    }
}

fn fetch_remote(stmt: &mut Statement<'_>, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
    key.canonical()?;
    let found = stmt
        .query_row(
            params![
                i64::from(key.kind),
                i64::from(key.shape as u8),
                i64::from(key.parent_kind),
                put_u64(key.parent_local),
                key.remote_int,
                key.remote_text.as_str(),
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(map_row_err)?;
    Ok(found.map(take_u64))
}

impl RawRow {
    fn into_row(self, kind: u16, local: u64) -> Result<IdRow, StorageError> {
        let shape = remote_shape(self.shape)?;
        let parent_kind = u16::try_from(self.parent_kind).map_err(|_| StorageError::Corrupt)?;
        let row = IdRow {
            kind,
            local,
            shape,
            parent_kind,
            parent_local: take_u64(self.parent_local),
            remote_int: self.remote_int,
            remote_text: self.remote_text,
        };
        row.canonical().map_err(|_| StorageError::Corrupt)?;
        Ok(row)
    }
}

pub(crate) struct Reader<'conn> {
    conn: &'conn Connection,
    local: RefCell<CachedStatement<'conn>>,
    remote: RefCell<CachedStatement<'conn>>,
    domain: RefCell<Option<DomainRead<'conn>>>,
    outbox: RefCell<Option<OutboxRead<'conn>>>,
}

impl<'conn> Reader<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self, StorageError> {
        Ok(Self {
            conn,
            local: RefCell::new(conn.prepare_cached(SELECT_BY_LOCAL).map_err(map_err)?),
            remote: RefCell::new(conn.prepare_cached(SELECT_BY_REMOTE).map_err(map_err)?),
            domain: RefCell::new(None),
            outbox: RefCell::new(None),
        })
    }

    fn domain(&self) -> Result<core::cell::RefMut<'_, DomainRead<'conn>>, StorageError> {
        {
            let mut slot = self.domain.try_borrow_mut().map_err(|_| StorageError::Io)?;
            if slot.is_none() {
                *slot = Some(DomainRead::prepare(self.conn)?);
            }
        }
        let slot = self.domain.try_borrow_mut().map_err(|_| StorageError::Io)?;
        core::cell::RefMut::filter_map(slot, |domain| domain.as_mut()).map_err(|_| StorageError::Io)
    }

    fn outbox(&self) -> Result<core::cell::RefMut<'_, OutboxRead<'conn>>, StorageError> {
        {
            let mut slot = self.outbox.try_borrow_mut().map_err(|_| StorageError::Io)?;
            if slot.is_none() {
                *slot = Some(OutboxRead::prepare(self.conn)?);
            }
        }
        let slot = self.outbox.try_borrow_mut().map_err(|_| StorageError::Io)?;
        core::cell::RefMut::filter_map(slot, |outbox| outbox.as_mut()).map_err(|_| StorageError::Io)
    }
}

impl IdRead for Reader<'_> {
    fn id_by_local(&self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError> {
        let mut stmt = self.local.try_borrow_mut().map_err(|_| StorageError::Io)?;
        fetch_local(&mut stmt, kind, local)
    }

    fn id_by_remote(&self, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        let mut stmt = self.remote.try_borrow_mut().map_err(|_| StorageError::Io)?;
        fetch_remote(&mut stmt, key)
    }

    fn alias_winner(&self, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError> {
        fetch_alias(self.conn, kind, dropped)
    }

    fn id_high_water(&self) -> Result<u64, StorageError> {
        fetch_high_water(self.conn)
    }
}

impl StoreRead for Reader<'_> {
    fn entity_bytes(&self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.domain()?.entity_bytes(kind, local)
    }

    fn outbox_row(&self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        self.domain()?.outbox_row(seq_id)
    }

    fn outbox_state(&self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        self.outbox()?.state(seq_id)
    }

    fn outbox_count(&self) -> Result<u64, StorageError> {
        self.domain()?.outbox_count()
    }

    fn entity_count(&self) -> Result<u64, StorageError> {
        self.domain()?.entity_count()
    }
}

pub(crate) struct Writer<'conn> {
    conn: &'conn Connection,
    local: CachedStatement<'conn>,
    remote: CachedStatement<'conn>,
    insert: CachedStatement<'conn>,
    delete: CachedStatement<'conn>,
    domain: Option<DomainWrite<'conn>>,
    outbox: Option<OutboxWrite<'conn>>,
    high: u64,
    pending: u64,
    mark: bool,
    loaded: bool,
}

impl<'conn> Writer<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self, StorageError> {
        Ok(Self {
            conn,
            local: conn.prepare_cached(SELECT_BY_LOCAL).map_err(map_err)?,
            remote: conn.prepare_cached(SELECT_BY_REMOTE).map_err(map_err)?,
            insert: conn.prepare_cached(INSERT_ID_SQL).map_err(map_err)?,
            delete: conn.prepare_cached(DELETE_ID_SQL).map_err(map_err)?,
            domain: None,
            outbox: None,
            high: 0,
            pending: 0,
            mark: false,
            loaded: false,
        })
    }

    fn load_mark(&mut self) -> Result<(), StorageError> {
        if self.loaded {
            return Ok(());
        }
        self.loaded = true;
        if read_user_version(self.conn)? < 5 {
            return Ok(());
        }
        let high = fetch_high_water(self.conn)?;
        self.high = high;
        self.pending = high;
        self.mark = true;
        Ok(())
    }

    pub(crate) fn flush_high(&mut self) -> Result<(), StorageError> {
        if !self.loaded || !self.mark || self.pending <= self.high {
            return Ok(());
        }
        self.conn
            .prepare_cached(yomi_storage::NOTE_HIGH_WATER_SQL)
            .map_err(map_err)?
            .execute(params![put_u64(self.pending)])
            .map_err(map_err)?;
        self.high = self.pending;
        Ok(())
    }

    fn domain(&mut self) -> Result<&mut DomainWrite<'conn>, StorageError> {
        if self.domain.is_none() {
            self.domain = Some(DomainWrite::prepare(self.conn)?);
        }
        match self.domain.as_mut() {
            Some(domain) => Ok(domain),
            None => Err(StorageError::Io),
        }
    }

    fn outbox_ops(&mut self) -> Result<&mut OutboxWrite<'conn>, StorageError> {
        if self.outbox.is_none() {
            self.outbox = Some(OutboxWrite::prepare(self.conn)?);
        }
        match self.outbox.as_mut() {
            Some(outbox) => Ok(outbox),
            None => Err(StorageError::Io),
        }
    }
}

impl IdWrite for Writer<'_> {
    fn insert_id(&mut self, row: &IdRow) -> Result<(), StorageError> {
        row.canonical()?;
        self.insert
            .execute(params![
                i64::from(row.kind),
                put_u64(row.local),
                i64::from(row.shape as u8),
                i64::from(row.parent_kind),
                put_u64(row.parent_local),
                row.remote_int,
                row.remote_text.as_str(),
            ])
            .map_err(map_err)?;
        self.note_local(row.local)?;
        if row.parent_local != 0 {
            self.note_local(row.parent_local)?;
        }
        Ok(())
    }

    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        let removed = self
            .delete
            .execute(params![i64::from(kind), put_u64(local)])
            .map_err(map_err)?;
        Ok(removed > 0)
    }

    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError> {
        fetch_local(&mut self.local, kind, local)
    }

    fn id_by_remote(&mut self, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        fetch_remote(&mut self.remote, key)
    }

    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), StorageError> {
        if dropped == winner {
            return Err(StorageError::Constraint);
        }
        let ord: i64 = self
            .conn
            .query_row(yomi_storage::NEXT_ALIAS_ORD_SQL, [], |row| row.get(0))
            .map_err(map_err)?;
        self.conn
            .prepare_cached(INSERT_ALIAS_SQL)
            .map_err(map_err)?
            .execute(params![
                i64::from(kind),
                put_u64(dropped),
                put_u64(winner),
                ord
            ])
            .map_err(map_err)?;
        Ok(())
    }

    fn alias_winner(&mut self, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError> {
        fetch_alias(self.conn, kind, dropped)
    }

    fn retarget_alias(&mut self, kind: u16, from: u64, to: u64) -> Result<(), StorageError> {
        self.conn
            .prepare_cached(RETARGET_ALIAS_SQL)
            .map_err(map_err)?
            .execute(params![i64::from(kind), put_u64(from), put_u64(to)])
            .map_err(map_err)?;
        Ok(())
    }

    fn id_high_water(&mut self) -> Result<u64, StorageError> {
        self.load_mark()?;
        Ok(self.high.max(self.pending))
    }

    fn prune_alias(&mut self, _kind: u16, _dropped: u64) -> Result<bool, StorageError> {
        crate::sql_rewrite::evict_one(self.conn)?;
        Ok(true)
    }

    fn alias_count(&mut self) -> Result<u64, StorageError> {
        fetch_alias_count(self.conn)
    }

    fn oldest_alias(&mut self) -> Result<Option<(u16, u64)>, StorageError> {
        fetch_oldest_alias(self.conn)
    }

    fn note_local(&mut self, local: u64) -> Result<(), StorageError> {
        self.load_mark()?;
        if self.mark && local > self.pending {
            self.pending = local;
        }
        Ok(())
    }

    fn scoped_children(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<Vec<(u16, u64, i64)>, StorageError> {
        let mut stmt = self
            .conn
            .prepare_cached(yomi_storage::SCOPED_CHILDREN_SQL)
            .map_err(map_err)?;
        let mut rows = stmt
            .query(params![i64::from(parent_kind), put_u64(parent_local)])
            .map_err(map_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(map_err)? {
            let kind: i64 = row.get(0).map_err(map_row_err)?;
            let local: i64 = row.get(1).map_err(map_row_err)?;
            let id: i64 = row.get(2).map_err(map_row_err)?;
            out.push((u16::try_from(kind).unwrap_or(0), take_u64(local), id));
        }
        Ok(out)
    }

    fn rewrite_outbox_local(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError> {
        crate::sql_rewrite::rewrite_live(self.conn, kind, dropped, winner)
    }

    fn evict_alias(&mut self) -> Result<(), StorageError> {
        crate::sql_rewrite::evict_one(self.conn)
    }
}

fn fetch_high_water(conn: &Connection) -> Result<u64, StorageError> {
    let found: i64 = conn
        .prepare_cached(ID_HIGH_WATER_SQL)
        .map_err(map_err)?
        .query_row([], |row| row.get(0))
        .map_err(map_row_err)?;
    Ok(take_u64(found))
}

fn fetch_alias_count(conn: &Connection) -> Result<u64, StorageError> {
    let found: i64 = conn
        .query_row(COUNT_ALIAS_SQL, [], |row| row.get(0))
        .map_err(map_row_err)?;
    Ok(take_u64(found))
}

fn fetch_oldest_alias(conn: &Connection) -> Result<Option<(u16, u64)>, StorageError> {
    conn.query_row(OLDEST_ALIAS_SQL, [], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
    })
    .optional()
    .map_err(map_row_err)
    .map(|found| found.map(|(kind, dropped)| (u16::try_from(kind).unwrap_or(0), take_u64(dropped))))
}

fn fetch_alias(conn: &Connection, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError> {
    conn.prepare_cached(SELECT_ALIAS_SQL)
        .map_err(map_err)?
        .query_row(params![i64::from(kind), put_u64(dropped)], |row| {
            row.get::<_, i64>(0)
        })
        .optional()
        .map_err(map_row_err)
        .map(|found| found.map(take_u64))
}

impl StorageTx for Writer<'_> {
    fn put_entity(&mut self, kind: u16, local: u64, bytes: &[u8]) -> Result<(), StorageError> {
        self.note_local(local)?;
        self.domain()?.put_entity(kind, local, bytes)
    }

    fn entity_bytes(&mut self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.domain()?.entity_bytes(kind, local)
    }

    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        self.note_local(row.target_local)?;
        self.domain()?.insert_outbox(row)
    }

    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        self.domain()?.outbox_row(seq_id)
    }

    fn outbox_state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        self.outbox_ops()?.state(seq_id)
    }

    fn claim_outbox(
        &mut self,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError> {
        self.outbox_ops()?.claim(now_ms, lease_ms)
    }

    fn fail_outbox(&mut self, fail: &OutboxFail) -> Result<LeaseWrite, StorageError> {
        self.outbox_ops()?.fail(fail)
    }

    fn park_outbox(&mut self, park: &OutboxPark) -> Result<LeaseWrite, StorageError> {
        self.outbox_ops()?.park(park)
    }

    fn wake_outbox(
        &mut self,
        waiting_kind: u16,
        waiting_local: u64,
    ) -> Result<usize, StorageError> {
        self.outbox_ops()?.wake(waiting_kind, waiting_local)
    }

    fn prune_outbox_dead_letter(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError> {
        self.outbox_ops()?.prune(now_ms, max_age_ms, max_rows)
    }
}
