use rusqlite::{Connection, OptionalExtension, params};
use yomi_storage::{
    CANONICAL_LOCAL_SQL, DELETE_ACK_SQL, LEASE_ACK_SQL, LeaseAck, RETARGET_ACK_SQL, StorageError,
    TARGET_ACK_SQL, put_u64, take_u16, take_u64,
};

use crate::sql::{map_err, map_row_err};

pub(crate) fn lease_ack(
    conn: &Connection,
    seq_id: u64,
    lease_gen: u64,
) -> Result<LeaseAck, StorageError> {
    let found = conn
        .prepare_cached(LEASE_ACK_SQL)
        .map_err(map_err)?
        .query_row(params![put_u64(seq_id)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })
        .optional()
        .map_err(map_row_err)?;
    let Some((status, lease, op, kind, local, winner, chain, id_hit, marker_hit)) = found else {
        return Ok(LeaseAck {
            missing: true,
            held: false,
            op_kind: 0,
            target_kind: 0,
            target_local: 0,
            acked: false,
        });
    };
    if chain.is_some() {
        return Err(StorageError::Constraint);
    }
    let _ = winner;
    Ok(LeaseAck {
        missing: false,
        held: status == 1 && take_u64(lease) == lease_gen,
        op_kind: take_u16(op)?,
        target_kind: take_u16(kind)?,
        target_local: take_u64(local),
        acked: id_hit != 0 || marker_hit != 0,
    })
}

pub(crate) fn target_acked(conn: &Connection, kind: u16, local: u64) -> Result<bool, StorageError> {
    let found = conn
        .prepare_cached(TARGET_ACK_SQL)
        .map_err(map_err)?
        .query_row(params![i64::from(kind), put_u64(local)], |row| {
            Ok((
                row.get::<_, Option<i64>>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(map_row_err)?;
    if found.1.is_some() {
        return Err(StorageError::Constraint);
    }
    Ok(found.2 != 0 || found.3 != 0)
}

pub(crate) fn canonical_local(
    conn: &Connection,
    kind: u16,
    local: u64,
) -> Result<u64, StorageError> {
    let found = conn
        .prepare_cached(CANONICAL_LOCAL_SQL)
        .map_err(map_err)?
        .query_row(params![i64::from(kind), put_u64(local)], |row| {
            Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?))
        })
        .map_err(map_row_err)?;
    if found.1.is_some() {
        return Err(StorageError::Constraint);
    }
    Ok(found.0.map(take_u64).unwrap_or(local))
}

pub(crate) fn retarget_ack_marker(
    conn: &Connection,
    kind: u16,
    dropped: u64,
    winner: u64,
) -> Result<(), StorageError> {
    conn.prepare_cached(RETARGET_ACK_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(dropped), put_u64(winner)])
        .map_err(map_err)?;
    conn.prepare_cached(DELETE_ACK_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(dropped)])
        .map_err(map_err)?;
    Ok(())
}
