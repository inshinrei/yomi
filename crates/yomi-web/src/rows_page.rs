use rusqlite::{Connection, OptionalExtension, params};
use yomi_storage::{
    PAGE_KIND_LATEST_SQL, PAGE_KIND_NEWER_SQL, PAGE_KIND_OLDER_SQL, PAGE_KIND_RANGE_SQL,
    PAGE_PARENT_LATEST_SQL, PAGE_PARENT_NEWER_SQL, PAGE_PARENT_OLDER_SQL, PAGE_PARENT_RANGE_SQL,
    PageScan, SELECT_ENTITY_ORDER_SQL, StorageError, put_order_u64, put_u64, take_order_u64,
    take_u64,
};

use crate::sql::{map_err, map_row_err};

pub(crate) fn entity_order(
    conn: &Connection,
    kind: u16,
    local: u64,
) -> Result<Option<(u64, u64)>, StorageError> {
    let mut stmt = conn
        .prepare_cached(SELECT_ENTITY_ORDER_SQL)
        .map_err(map_err)?;
    let found = stmt
        .query_row(params![i64::from(kind), put_u64(local)], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })
        .optional()
        .map_err(map_row_err)?;
    Ok(found.map(|(rank, rev)| (take_order_u64(rank), take_u64(rev))))
}

pub(crate) fn visit_page_stamps(
    conn: &Connection,
    kind: u16,
    parent: Option<(u16, u64)>,
    scan: PageScan,
    limit: u32,
    visit: &mut dyn FnMut(u64, u64, u64),
) -> Result<(), StorageError> {
    match (parent, scan) {
        (None, PageScan::Latest) => visit_kind(conn, PAGE_KIND_LATEST_SQL, kind, limit, visit),
        (None, PageScan::OlderThan { rank, local }) => {
            visit_kind_cursor(conn, PAGE_KIND_OLDER_SQL, kind, rank, local, limit, visit)
        }
        (None, PageScan::NewerThan { rank, local }) => {
            visit_kind_cursor(conn, PAGE_KIND_NEWER_SQL, kind, rank, local, limit, visit)
        }
        (Some(parent), PageScan::Latest) => {
            visit_parent(conn, PAGE_PARENT_LATEST_SQL, kind, parent, limit, visit)
        }
        (Some(parent), PageScan::OlderThan { rank, local }) => visit_parent_cursor(
            conn,
            PAGE_PARENT_OLDER_SQL,
            kind,
            parent,
            rank,
            local,
            limit,
            visit,
        ),
        (Some(parent), PageScan::NewerThan { rank, local }) => visit_parent_cursor(
            conn,
            PAGE_PARENT_NEWER_SQL,
            kind,
            parent,
            rank,
            local,
            limit,
            visit,
        ),
        (
            None,
            PageScan::Between {
                lo_rank,
                lo_local,
                hi_rank,
                hi_local,
            },
        ) => visit_kind_range(
            conn, kind, lo_rank, lo_local, hi_rank, hi_local, limit, visit,
        ),
        (
            Some(parent),
            PageScan::Between {
                lo_rank,
                lo_local,
                hi_rank,
                hi_local,
            },
        ) => visit_parent_range(
            conn, kind, parent, lo_rank, lo_local, hi_rank, hi_local, limit, visit,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn visit_kind_range(
    conn: &Connection,
    kind: u16,
    lo_rank: u64,
    lo_local: u64,
    hi_rank: u64,
    hi_local: u64,
    limit: u32,
    visit: &mut dyn FnMut(u64, u64, u64),
) -> Result<(), StorageError> {
    let mut stmt = conn.prepare_cached(PAGE_KIND_RANGE_SQL).map_err(map_err)?;
    let mut query = stmt
        .query(params![
            i64::from(kind),
            put_order_u64(lo_rank),
            put_order_u64(lo_local),
            put_order_u64(hi_rank),
            put_order_u64(hi_local),
            i64::from(limit)
        ])
        .map_err(map_err)?;
    while let Some(row) = query.next().map_err(map_err)? {
        visit_page_row(row, visit)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn visit_parent_range(
    conn: &Connection,
    kind: u16,
    parent: (u16, u64),
    lo_rank: u64,
    lo_local: u64,
    hi_rank: u64,
    hi_local: u64,
    limit: u32,
    visit: &mut dyn FnMut(u64, u64, u64),
) -> Result<(), StorageError> {
    let mut stmt = conn
        .prepare_cached(PAGE_PARENT_RANGE_SQL)
        .map_err(map_err)?;
    let mut query = stmt
        .query(params![
            i64::from(kind),
            i64::from(parent.0),
            put_u64(parent.1),
            put_order_u64(lo_rank),
            put_order_u64(lo_local),
            put_order_u64(hi_rank),
            put_order_u64(hi_local),
            i64::from(limit)
        ])
        .map_err(map_err)?;
    while let Some(row) = query.next().map_err(map_err)? {
        visit_page_row(row, visit)?;
    }
    Ok(())
}

fn visit_kind(
    conn: &Connection,
    sql: &str,
    kind: u16,
    limit: u32,
    visit: &mut dyn FnMut(u64, u64, u64),
) -> Result<(), StorageError> {
    let mut stmt = conn.prepare_cached(sql).map_err(map_err)?;
    let mut query = stmt
        .query(params![i64::from(kind), i64::from(limit)])
        .map_err(map_err)?;
    while let Some(row) = query.next().map_err(map_err)? {
        visit_page_row(row, visit)?;
    }
    Ok(())
}

fn visit_kind_cursor(
    conn: &Connection,
    sql: &str,
    kind: u16,
    rank: u64,
    local: u64,
    limit: u32,
    visit: &mut dyn FnMut(u64, u64, u64),
) -> Result<(), StorageError> {
    let mut stmt = conn.prepare_cached(sql).map_err(map_err)?;
    let mut query = stmt
        .query(params![
            i64::from(kind),
            put_order_u64(rank),
            put_order_u64(local),
            i64::from(limit)
        ])
        .map_err(map_err)?;
    while let Some(row) = query.next().map_err(map_err)? {
        visit_page_row(row, visit)?;
    }
    Ok(())
}

fn visit_parent(
    conn: &Connection,
    sql: &str,
    kind: u16,
    parent: (u16, u64),
    limit: u32,
    visit: &mut dyn FnMut(u64, u64, u64),
) -> Result<(), StorageError> {
    let mut stmt = conn.prepare_cached(sql).map_err(map_err)?;
    let mut query = stmt
        .query(params![
            i64::from(kind),
            i64::from(parent.0),
            put_u64(parent.1),
            i64::from(limit)
        ])
        .map_err(map_err)?;
    while let Some(row) = query.next().map_err(map_err)? {
        visit_page_row(row, visit)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn visit_parent_cursor(
    conn: &Connection,
    sql: &str,
    kind: u16,
    parent: (u16, u64),
    rank: u64,
    local: u64,
    limit: u32,
    visit: &mut dyn FnMut(u64, u64, u64),
) -> Result<(), StorageError> {
    let mut stmt = conn.prepare_cached(sql).map_err(map_err)?;
    let mut query = stmt
        .query(params![
            i64::from(kind),
            i64::from(parent.0),
            put_u64(parent.1),
            put_order_u64(rank),
            put_order_u64(local),
            i64::from(limit)
        ])
        .map_err(map_err)?;
    while let Some(row) = query.next().map_err(map_err)? {
        visit_page_row(row, visit)?;
    }
    Ok(())
}

fn visit_page_row(
    row: &rusqlite::Row<'_>,
    visit: &mut dyn FnMut(u64, u64, u64),
) -> Result<(), StorageError> {
    let local = take_u64(row.get::<_, i64>(0).map_err(map_row_err)?);
    let rank = take_order_u64(row.get::<_, i64>(1).map_err(map_row_err)?);
    let rev = take_u64(row.get::<_, i64>(2).map_err(map_row_err)?);
    visit(local, rank, rev);
    Ok(())
}
