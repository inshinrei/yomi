use std::cell::RefCell;

use rusqlite::{CachedStatement, Connection, OptionalExtension, Statement, params};
use yomi_storage::{
    COUNT_ENTITY_SQL, COUNT_OUTBOX_SQL, DELETE_ENTITY_SQL, EntityListRow, INSERT_OUTBOX_SQL,
    LIST_ENTITY_KIND_SQL, LIST_ENTITY_KIND_STAMP_SQL, LIST_ENTITY_PARENT_SQL,
    LIST_ENTITY_PARENT_STAMP_SQL, OutboxInsert, OutboxRow, SELECT_ENTITY_PARENT_SQL,
    SELECT_ENTITY_REV_BYTES_SQL, SELECT_ENTITY_REV_SQL, SELECT_ENTITY_SQL, SELECT_OUTBOX_SQL,
    StorageError, UPSERT_ENTITY_SQL, put_order_u64, put_u64, take_order_u64, take_u16, take_u64,
};

use super::sql::{map_err, map_row_err};

pub(crate) struct DomainWrite<'conn> {
    conn: &'conn Connection,
    entity: CachedStatement<'conn>,
    insert_outbox: CachedStatement<'conn>,
    outbox: CachedStatement<'conn>,
}

pub(crate) struct DomainRead<'conn> {
    conn: &'conn Connection,
    entity: RefCell<CachedStatement<'conn>>,
    outbox: RefCell<CachedStatement<'conn>>,
    outbox_count: RefCell<CachedStatement<'conn>>,
    entity_count: RefCell<CachedStatement<'conn>>,
}

impl<'conn> DomainWrite<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self, StorageError> {
        Ok(Self {
            conn,
            entity: conn.prepare_cached(SELECT_ENTITY_SQL).map_err(map_err)?,
            insert_outbox: conn.prepare_cached(INSERT_OUTBOX_SQL).map_err(map_err)?,
            outbox: conn.prepare_cached(SELECT_OUTBOX_SQL).map_err(map_err)?,
        })
    }

    pub(crate) fn put_entity(
        &mut self,
        kind: u16,
        local: u64,
        bytes: &[u8],
        parent: yomi_storage::EntityParentWrite,
        rank: yomi_storage::EntityRankWrite,
    ) -> Result<(), StorageError> {
        let (parent_mode, parent_kind, parent_local) = match parent {
            yomi_storage::EntityParentWrite::Keep => (0_i64, None, None),
            yomi_storage::EntityParentWrite::Set {
                kind: parent_kind,
                local: parent_local,
            } => (1, Some(i64::from(parent_kind)), Some(put_u64(parent_local))),
            yomi_storage::EntityParentWrite::Clear => (2, None, None),
        };
        let (rank_mode, rank_value) = match rank {
            yomi_storage::EntityRankWrite::Keep => (0_i64, put_order_u64(local)),
            yomi_storage::EntityRankWrite::Set(rank) => (1, put_order_u64(rank)),
        };
        self.conn
            .prepare_cached(UPSERT_ENTITY_SQL)
            .map_err(map_err)?
            .execute(params![
                i64::from(kind),
                put_u64(local),
                bytes,
                parent_kind,
                parent_local,
                rank_value,
                parent_mode,
                rank_mode,
                put_order_u64(local)
            ])
            .map_err(map_err)?;
        Ok(())
    }

    pub(crate) fn entity_bytes(
        &mut self,
        kind: u16,
        local: u64,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        fetch_entity(&mut self.entity, kind, local)
    }

    pub(crate) fn entity_parent(
        &mut self,
        kind: u16,
        local: u64,
    ) -> Result<Option<(u16, u64)>, StorageError> {
        let mut stmt = self
            .conn
            .prepare_cached(SELECT_ENTITY_PARENT_SQL)
            .map_err(map_err)?;
        fetch_parent(&mut stmt, kind, local)
    }

    pub(crate) fn delete_entity(&mut self, kind: u16, local: u64) -> Result<(), StorageError> {
        self.conn
            .prepare_cached(DELETE_ENTITY_SQL)
            .map_err(map_err)?
            .execute(params![i64::from(kind), put_u64(local)])
            .map_err(map_err)?;
        Ok(())
    }

    pub(crate) fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        self.insert_outbox
            .execute(params![
                i64::from(row.target_kind),
                put_u64(row.target_local),
                i64::from(row.op_kind),
                row.payload,
                put_u64(row.now_ms),
            ])
            .map_err(map_err)?;
        let seq = self.conn.last_insert_rowid();
        u64::try_from(seq).map_err(|_| StorageError::Corrupt)
    }

    pub(crate) fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        fetch_outbox(&mut self.outbox, seq_id)
    }
}

impl<'conn> DomainRead<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self, StorageError> {
        Ok(Self {
            conn,
            entity: RefCell::new(conn.prepare_cached(SELECT_ENTITY_SQL).map_err(map_err)?),
            outbox: RefCell::new(conn.prepare_cached(SELECT_OUTBOX_SQL).map_err(map_err)?),
            outbox_count: RefCell::new(conn.prepare_cached(COUNT_OUTBOX_SQL).map_err(map_err)?),
            entity_count: RefCell::new(conn.prepare_cached(COUNT_ENTITY_SQL).map_err(map_err)?),
        })
    }

    pub(crate) fn entity_bytes(
        &self,
        kind: u16,
        local: u64,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let mut stmt = self.entity.try_borrow_mut().map_err(|_| StorageError::Io)?;
        fetch_entity(&mut stmt, kind, local)
    }

    pub(crate) fn entity_parent(
        &self,
        kind: u16,
        local: u64,
    ) -> Result<Option<(u16, u64)>, StorageError> {
        let mut stmt = self
            .conn
            .prepare_cached(SELECT_ENTITY_PARENT_SQL)
            .map_err(map_err)?;
        fetch_parent(&mut stmt, kind, local)
    }

    pub(crate) fn entity_rev(&self, kind: u16, local: u64) -> Result<Option<u64>, StorageError> {
        let mut stmt = self
            .conn
            .prepare_cached(SELECT_ENTITY_REV_SQL)
            .map_err(map_err)?;
        fetch_rev(&mut stmt, kind, local)
    }

    pub(crate) fn outbox_row(&self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        let mut stmt = self.outbox.try_borrow_mut().map_err(|_| StorageError::Io)?;
        fetch_outbox(&mut stmt, seq_id)
    }

    pub(crate) fn outbox_count(&self) -> Result<u64, StorageError> {
        count(&self.outbox_count)
    }

    pub(crate) fn entity_count(&self) -> Result<u64, StorageError> {
        count(&self.entity_count)
    }

    pub(crate) fn list_entities(
        &self,
        kind: u16,
        parent: Option<(u16, u64)>,
        limit: u32,
    ) -> Result<Vec<EntityListRow>, StorageError> {
        list_entities(self.conn, kind, parent, limit)
    }

    pub(crate) fn entity_row_into(
        &self,
        kind: u16,
        local: u64,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        let mut stmt = self
            .conn
            .prepare_cached(SELECT_ENTITY_REV_BYTES_SQL)
            .map_err(map_err)?;
        let found = stmt
            .query_row(params![i64::from(kind), put_u64(local)], |row| {
                let rev = row.get::<_, i64>(0)?;
                let blob = row.get_ref(1)?.as_blob()?;
                out.clear();
                out.extend_from_slice(blob);
                Ok(rev)
            })
            .optional()
            .map_err(map_row_err)?;
        Ok(found.map(take_u64))
    }

    pub(crate) fn visit_entities(
        &self,
        kind: u16,
        parent: Option<(u16, u64)>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), StorageError> {
        visit_entities(self.conn, kind, parent, limit, visit)
    }

    pub(crate) fn visit_stamps(
        &self,
        kind: u16,
        parent: Option<(u16, u64)>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64),
    ) -> Result<(), StorageError> {
        visit_stamps(self.conn, kind, parent, limit, visit)
    }

    pub(crate) fn entity_order(
        &self,
        kind: u16,
        local: u64,
    ) -> Result<Option<(u64, u64)>, StorageError> {
        super::rows_page::entity_order(self.conn, kind, local)
    }

    pub(crate) fn visit_page_stamps(
        &self,
        kind: u16,
        parent: Option<(u16, u64)>,
        scan: yomi_storage::PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        super::rows_page::visit_page_stamps(self.conn, kind, parent, scan, limit, visit)
    }
}

fn fetch_entity(
    stmt: &mut Statement<'_>,
    kind: u16,
    local: u64,
) -> Result<Option<Vec<u8>>, StorageError> {
    stmt.query_row(params![i64::from(kind), put_u64(local)], |row| row.get(0))
        .optional()
        .map_err(map_row_err)
}

fn fetch_parent(
    stmt: &mut Statement<'_>,
    kind: u16,
    local: u64,
) -> Result<Option<(u16, u64)>, StorageError> {
    let found = stmt
        .query_row(params![i64::from(kind), put_u64(local)], |row| {
            Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?))
        })
        .optional()
        .map_err(map_row_err)?;
    match found {
        None | Some((None, None)) => Ok(None),
        Some((Some(parent_kind), Some(parent_local))) => {
            Ok(Some((take_u16(parent_kind)?, take_u64(parent_local))))
        }
        Some(_) => Err(StorageError::Corrupt),
    }
}

fn fetch_outbox(stmt: &mut Statement<'_>, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
    let found = stmt
        .query_row(params![put_u64(seq_id)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Vec<u8>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .optional()
        .map_err(map_row_err)?;
    match found {
        None => Ok(None),
        Some((kind, local, op, payload, created, status)) => Ok(Some(OutboxRow {
            seq_id,
            target_kind: u16::try_from(kind).map_err(|_| StorageError::Corrupt)?,
            target_local: take_u64(local),
            op_kind: u16::try_from(op).map_err(|_| StorageError::Corrupt)?,
            payload,
            created_at_ms: take_u64(created),
            status: u8::try_from(status).map_err(|_| StorageError::Corrupt)?,
        })),
    }
}

fn list_entities(
    conn: &Connection,
    kind: u16,
    parent: Option<(u16, u64)>,
    limit: u32,
) -> Result<Vec<EntityListRow>, StorageError> {
    let mut rows = Vec::new();
    match parent {
        None => {
            let mut stmt = conn.prepare_cached(LIST_ENTITY_KIND_SQL).map_err(map_err)?;
            let mut query = stmt
                .query(params![i64::from(kind), i64::from(limit)])
                .map_err(map_err)?;
            while let Some(row) = query.next().map_err(map_err)? {
                rows.push(read_list_row(row)?);
            }
        }
        Some((parent_kind, parent_local)) => {
            let mut stmt = conn
                .prepare_cached(LIST_ENTITY_PARENT_SQL)
                .map_err(map_err)?;
            let mut query = stmt
                .query(params![
                    i64::from(kind),
                    i64::from(parent_kind),
                    put_u64(parent_local),
                    i64::from(limit)
                ])
                .map_err(map_err)?;
            while let Some(row) = query.next().map_err(map_err)? {
                rows.push(read_list_row(row)?);
            }
        }
    }
    Ok(rows)
}

fn visit_entities(
    conn: &Connection,
    kind: u16,
    parent: Option<(u16, u64)>,
    limit: u32,
    visit: &mut dyn FnMut(u64, u64, &[u8]),
) -> Result<(), StorageError> {
    match parent {
        None => {
            let mut stmt = conn.prepare_cached(LIST_ENTITY_KIND_SQL).map_err(map_err)?;
            let mut query = stmt
                .query(params![i64::from(kind), i64::from(limit)])
                .map_err(map_err)?;
            while let Some(row) = query.next().map_err(map_err)? {
                visit_list_row(row, visit)?;
            }
        }
        Some((parent_kind, parent_local)) => {
            let mut stmt = conn
                .prepare_cached(LIST_ENTITY_PARENT_SQL)
                .map_err(map_err)?;
            let mut query = stmt
                .query(params![
                    i64::from(kind),
                    i64::from(parent_kind),
                    put_u64(parent_local),
                    i64::from(limit)
                ])
                .map_err(map_err)?;
            while let Some(row) = query.next().map_err(map_err)? {
                visit_list_row(row, visit)?;
            }
        }
    }
    Ok(())
}

fn visit_stamps(
    conn: &Connection,
    kind: u16,
    parent: Option<(u16, u64)>,
    limit: u32,
    visit: &mut dyn FnMut(u64, u64),
) -> Result<(), StorageError> {
    match parent {
        None => {
            let mut stmt = conn
                .prepare_cached(LIST_ENTITY_KIND_STAMP_SQL)
                .map_err(map_err)?;
            let mut query = stmt
                .query(params![i64::from(kind), i64::from(limit)])
                .map_err(map_err)?;
            while let Some(row) = query.next().map_err(map_err)? {
                visit_stamp_row(row, visit)?;
            }
        }
        Some((parent_kind, parent_local)) => {
            let mut stmt = conn
                .prepare_cached(LIST_ENTITY_PARENT_STAMP_SQL)
                .map_err(map_err)?;
            let mut query = stmt
                .query(params![
                    i64::from(kind),
                    i64::from(parent_kind),
                    put_u64(parent_local),
                    i64::from(limit)
                ])
                .map_err(map_err)?;
            while let Some(row) = query.next().map_err(map_err)? {
                visit_stamp_row(row, visit)?;
            }
        }
    }
    Ok(())
}

fn visit_stamp_row(
    row: &rusqlite::Row<'_>,
    visit: &mut dyn FnMut(u64, u64),
) -> Result<(), StorageError> {
    let local = take_u64(row.get::<_, i64>(0).map_err(map_row_err)?);
    let rev = take_u64(row.get::<_, i64>(1).map_err(map_row_err)?);
    visit(local, rev);
    Ok(())
}

fn visit_list_row(
    row: &rusqlite::Row<'_>,
    visit: &mut dyn FnMut(u64, u64, &[u8]),
) -> Result<(), StorageError> {
    let local = take_u64(row.get::<_, i64>(0).map_err(map_row_err)?);
    let rev = take_u64(row.get::<_, i64>(4).map_err(map_row_err)?);
    let blob = row
        .get_ref(5)
        .map_err(map_row_err)?
        .as_blob()
        .map_err(|_| StorageError::Corrupt)?;
    visit(local, rev, blob);
    Ok(())
}

fn fetch_rev(stmt: &mut Statement<'_>, kind: u16, local: u64) -> Result<Option<u64>, StorageError> {
    let found = stmt
        .query_row(params![i64::from(kind), put_u64(local)], |row| {
            row.get::<_, i64>(0)
        })
        .optional()
        .map_err(map_row_err)?;
    Ok(found.map(take_u64))
}

fn read_list_row(row: &rusqlite::Row<'_>) -> Result<EntityListRow, StorageError> {
    let local = take_u64(row.get::<_, i64>(0).map_err(map_row_err)?);
    let parent_kind = row.get::<_, Option<i64>>(1).map_err(map_row_err)?;
    let parent_local = row.get::<_, Option<i64>>(2).map_err(map_row_err)?;
    let rank = take_order_u64(row.get::<_, i64>(3).map_err(map_row_err)?);
    let rev = take_u64(row.get::<_, i64>(4).map_err(map_row_err)?);
    let bytes = row.get::<_, Vec<u8>>(5).map_err(map_row_err)?;
    let parent = match (parent_kind, parent_local) {
        (None, None) => None,
        (Some(kind), Some(local)) => Some((take_u16(kind)?, take_u64(local))),
        _ => return Err(StorageError::Corrupt),
    };
    Ok(EntityListRow {
        local,
        parent,
        rank,
        rev,
        bytes,
    })
}

fn count(stmt: &RefCell<CachedStatement<'_>>) -> Result<u64, StorageError> {
    let mut stmt = stmt.try_borrow_mut().map_err(|_| StorageError::Io)?;
    let value: i64 = stmt.query_row([], |row| row.get(0)).map_err(map_row_err)?;
    u64::try_from(value).map_err(|_| StorageError::Corrupt)
}
