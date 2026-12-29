use std::collections::HashSet;

use rusqlite::{Connection, params};
use yomi_storage::{PayloadRewrite, StorageError, put_u64};

use crate::sql::{map_err, map_row_err};

pub(crate) fn rewrite_live(
    conn: &Connection,
    kind: u16,
    dropped: u64,
    winner: u64,
) -> Result<(), StorageError> {
    conn.prepare_cached(yomi_storage::REWRITE_WAITING_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(dropped), put_u64(winner)])
        .map_err(map_err)?;
    crate::sql_ack::retarget_ack_marker(conn, kind, dropped, winner)?;
    let mut stmt = conn
        .prepare_cached(yomi_storage::LIVE_OUTBOX_SQL)
        .map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut updates = Vec::new();
    let mut targets = Vec::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        let seq: i64 = row.get(0).map_err(map_row_err)?;
        let payload = blob(row, 1)?;
        let target_kind = yomi_storage::take_u16(row.get::<_, i64>(2).map_err(map_row_err)?)?;
        let target_local = yomi_storage::take_u64(row.get::<_, i64>(3).map_err(map_row_err)?);
        let lease_gen = yomi_storage::take_u64(row.get::<_, i64>(4).map_err(map_row_err)?);
        let attempts = yomi_storage::take_u8(row.get::<_, i64>(5).map_err(map_row_err)?)?;
        let status = yomi_storage::take_u8(row.get::<_, i64>(6).map_err(map_row_err)?)?;
        if yomi_storage::holds_claim_bytes(status) {
            continue;
        }
        let keep = yomi_storage::keeps_req_id(lease_gen, attempts, status);
        match yomi_storage::rewrite_payload(payload, kind, dropped, winner, keep)? {
            PayloadRewrite::Pin => {}
            rewrite => {
                if !keep && target_kind == kind && target_local == dropped {
                    targets.push(seq);
                }
                if let PayloadRewrite::Bytes(next) = rewrite {
                    updates.push((seq, next));
                }
            }
        }
    }
    drop(rows);
    drop(stmt);
    for seq in targets {
        conn.prepare_cached(yomi_storage::REWRITE_ROW_TARGET_SQL)
            .map_err(map_err)?
            .execute(params![seq, put_u64(winner)])
            .map_err(map_err)?;
    }
    for (seq, payload) in updates {
        conn.prepare_cached(yomi_storage::WRITE_PAYLOAD_SQL)
            .map_err(map_err)?
            .execute(params![seq, payload])
            .map_err(map_err)?;
    }
    Ok(())
}

pub(crate) fn evict_excess(conn: &Connection) -> Result<(), StorageError> {
    let mut count: u64 = {
        let found: i64 = conn
            .query_row(yomi_storage::COUNT_ALIAS_SQL, [], |row| row.get(0))
            .map_err(map_row_err)?;
        yomi_storage::take_u64(found)
    };
    if count <= yomi_storage::ALIAS_RETENTION {
        return Ok(());
    }
    let pins = pinned_keys(conn)?;
    let mut stmt = conn
        .prepare_cached(yomi_storage::LIST_ALIAS_SQL)
        .map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut ordered = Vec::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        let kind = yomi_storage::take_u16(row.get::<_, i64>(0).map_err(map_row_err)?)?;
        let dropped = yomi_storage::take_u64(row.get::<_, i64>(1).map_err(map_row_err)?);
        ordered.push((kind, dropped));
    }
    drop(rows);
    drop(stmt);
    let mut drop = Vec::new();
    for (kind, dropped) in ordered {
        if count <= yomi_storage::ALIAS_RETENTION {
            break;
        }
        if pins.contains(&(kind, dropped)) {
            continue;
        }
        drop.push((kind, dropped));
        count -= 1;
    }
    for (kind, dropped) in drop {
        conn.prepare_cached(yomi_storage::PRUNE_ALIAS_SQL)
            .map_err(map_err)?
            .execute(params![i64::from(kind), put_u64(dropped)])
            .map_err(map_err)?;
    }
    Ok(())
}

fn pinned_keys(conn: &Connection) -> Result<HashSet<(u16, u64)>, StorageError> {
    let mut stmt = conn
        .prepare_cached(yomi_storage::PIN_OUTBOX_SQL)
        .map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut pins = HashSet::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        let payload = blob(row, 0)?;
        let target_kind = yomi_storage::take_u16(row.get::<_, i64>(1).map_err(map_row_err)?)?;
        let target_local = yomi_storage::take_u64(row.get::<_, i64>(2).map_err(map_row_err)?);
        pins.insert((target_kind, target_local));
        if let (Some(kind), Some(local)) = (
            row.get::<_, Option<i64>>(3).map_err(map_row_err)?,
            row.get::<_, Option<i64>>(4).map_err(map_row_err)?,
        ) {
            pins.insert((yomi_storage::take_u16(kind)?, yomi_storage::take_u64(local)));
        }
        yomi_storage::payload_keys(payload, |kind, local| {
            pins.insert((kind, local));
        })?;
    }
    Ok(pins)
}

fn blob<'a>(row: &'a rusqlite::Row<'_>, idx: usize) -> Result<&'a [u8], StorageError> {
    row.get_ref(idx)
        .map_err(map_row_err)?
        .as_blob()
        .map_err(|_| StorageError::Corrupt)
}
