use rusqlite::{Connection, OptionalExtension, params};
use yomi_storage::{
    ACK_MARKER_RETENTION, COUNT_ACK_SQL, DELETE_ACK_SQL, EVICT_ACK_SQL, LEASE_ACK_SQL, LeaseAck,
    StorageError, UPSERT_ACK_SQL, put_u64, take_u16, take_u64,
};

use crate::sql::{map_err, map_row_err};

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
    let count: i64 = conn
        .prepare_cached(COUNT_ACK_SQL)
        .map_err(map_err)?
        .query_row([], |row| row.get(0))
        .map_err(map_row_err)?;
    let extra = take_u64(count).saturating_sub(ACK_MARKER_RETENTION);
    if extra > 0 {
        conn.prepare_cached(EVICT_ACK_SQL)
            .map_err(map_err)?
            .execute(params![
                i64::try_from(extra).map_err(|_| StorageError::Constraint)?
            ])
            .map_err(map_err)?;
    }
    Ok(())
}
