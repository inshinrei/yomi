use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use yomi_storage::{
    ACK_MARKER_RETENTION, COUNT_ACK_SQL, DELETE_ACK_SQL, LEASE_ACK_SQL, LIST_ACK_SQL,
    LIVE_OUTBOX_TARGET_SQL, LeaseAck, RECLAIM_BOUND_ACK_SQL, StorageError, UPSERT_ACK_SQL, put_u64,
    take_u16, take_u64,
};

use super::sql::{map_err, map_row_err};

pub(crate) fn lease_ack(
    conn: &Connection,
    seq_id: u64,
    lease_gen: u64,
) -> Result<Option<LeaseAck>, StorageError> {
    let found = conn
        .prepare_cached(LEASE_ACK_SQL)
        .map_err(map_err)?
        .query_row(params![put_u64(seq_id)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })
        .optional()
        .map_err(map_row_err)?;
    let Some((status, lease, op, local, chain, id_hit, marker_hit)) = found else {
        return Ok(None);
    };
    if chain.is_some() {
        return Err(StorageError::Constraint);
    }
    Ok(Some(LeaseAck {
        held: status == 1 && take_u64(lease) == lease_gen,
        op_kind: take_u16(op)?,
        target_local: take_u64(local),
        acked: id_hit != 0 || marker_hit != 0,
    }))
}

pub(crate) fn drop_ack_marker(
    conn: &Connection,
    kind: u16,
    local: u64,
) -> Result<(), StorageError> {
    conn.prepare_cached(DELETE_ACK_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(local)])
        .map_err(map_err)?;
    Ok(())
}

pub(crate) fn put_ack_marker(
    conn: &Connection,
    kind: u16,
    local: u64,
    marker: &str,
) -> Result<(), StorageError> {
    conn.prepare_cached(UPSERT_ACK_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(local), marker])
        .map_err(map_err)?;
    evict_ack_markers(conn)
}

fn evict_ack_markers(conn: &Connection) -> Result<(), StorageError> {
    let mut count = marker_count(conn)?;
    if count <= ACK_MARKER_RETENTION {
        return Ok(());
    }
    conn.prepare_cached(RECLAIM_BOUND_ACK_SQL)
        .map_err(map_err)?
        .execute([])
        .map_err(map_err)?;
    count = marker_count(conn)?;
    if count <= ACK_MARKER_RETENTION {
        return Ok(());
    }
    let pins = live_targets(conn)?;
    let mut stmt = conn.prepare_cached(LIST_ACK_SQL).map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut ordered = Vec::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        let kind = take_u16(row.get::<_, i64>(0).map_err(map_row_err)?)?;
        let local = take_u64(row.get::<_, i64>(1).map_err(map_row_err)?);
        ordered.push((kind, local));
    }
    drop(rows);
    drop(stmt);
    for (kind, local) in ordered {
        if count <= ACK_MARKER_RETENTION {
            break;
        }
        if pins.contains(&(kind, local)) {
            continue;
        }
        drop_ack_marker(conn, kind, local)?;
        count -= 1;
    }
    Ok(())
}

fn marker_count(conn: &Connection) -> Result<u64, StorageError> {
    let count: i64 = conn
        .prepare_cached(COUNT_ACK_SQL)
        .map_err(map_err)?
        .query_row([], |row| row.get(0))
        .map_err(map_row_err)?;
    Ok(take_u64(count))
}

fn live_targets(conn: &Connection) -> Result<HashSet<(u16, u64)>, StorageError> {
    let mut stmt = conn
        .prepare_cached(LIVE_OUTBOX_TARGET_SQL)
        .map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut pins = HashSet::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        let kind = take_u16(row.get::<_, i64>(0).map_err(map_row_err)?)?;
        let local = take_u64(row.get::<_, i64>(1).map_err(map_row_err)?);
        pins.insert((kind, local));
    }
    Ok(pins)
}
