use rusqlite::{Connection, params};
use yomi_storage::{
    LIST_ALIAS_SQL, LIVE_OUTBOX_SQL, PRUNE_ALIAS_SQL, PayloadRewrite, REWRITE_TARGET_SQL,
    REWRITE_WAITING_SQL, StorageError, WRITE_PAYLOAD_SQL, holds_claim_bytes, pins_alias, put_u64,
    rewrite_payload, take_u64,
};

use super::sql::{fetch_alias_count, map_err, map_row_err};

pub(crate) fn rewrite_live(
    conn: &Connection,
    kind: u16,
    dropped: u64,
    winner: u64,
) -> Result<(), StorageError> {
    conn.prepare_cached(REWRITE_TARGET_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(dropped), put_u64(winner)])
        .map_err(map_err)?;
    conn.prepare_cached(REWRITE_WAITING_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(dropped), put_u64(winner)])
        .map_err(map_err)?;
    let mut stmt = conn.prepare_cached(LIVE_OUTBOX_SQL).map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut updates = Vec::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        let seq: i64 = row.get(0).map_err(map_row_err)?;
        let payload: Vec<u8> = row.get(1).map_err(map_row_err)?;
        let lease_gen = take_u64(row.get::<_, i64>(4).map_err(map_row_err)?);
        let attempts = u8::try_from(row.get::<_, i64>(5).map_err(map_row_err)?).unwrap_or(u8::MAX);
        let status = u8::try_from(row.get::<_, i64>(6).map_err(map_row_err)?).unwrap_or(u8::MAX);
        if holds_claim_bytes(status) {
            continue;
        }
        let keep = yomi_storage::keeps_req_id(lease_gen, attempts, status);
        if let PayloadRewrite::Bytes(next) = rewrite_payload(&payload, kind, dropped, winner, keep)?
        {
            updates.push((seq, next));
        }
    }
    drop(rows);
    drop(stmt);
    for (seq, payload) in updates {
        conn.prepare_cached(WRITE_PAYLOAD_SQL)
            .map_err(map_err)?
            .execute(params![seq, payload])
            .map_err(map_err)?;
    }
    Ok(())
}

pub(crate) fn evict_excess(conn: &Connection) -> Result<(), StorageError> {
    let mut count = fetch_alias_count(conn)?;
    if count <= yomi_storage::ALIAS_RETENTION {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(LIST_ALIAS_SQL).map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut ordered = Vec::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        let kind = u16::try_from(row.get::<_, i64>(0).map_err(map_row_err)?).unwrap_or(0);
        let dropped = take_u64(row.get::<_, i64>(1).map_err(map_row_err)?);
        ordered.push((kind, dropped));
    }
    drop(rows);
    drop(stmt);
    let mut drop = Vec::new();
    for (kind, dropped) in ordered {
        if count <= yomi_storage::ALIAS_RETENTION {
            break;
        }
        if alias_pinned(conn, kind, dropped)? {
            continue;
        }
        drop.push((kind, dropped));
        count -= 1;
    }
    for (kind, dropped) in drop {
        conn.prepare_cached(PRUNE_ALIAS_SQL)
            .map_err(map_err)?
            .execute(params![
                i64::from(kind),
                put_u64(dropped),
                put_u64(yomi_storage::ALIAS_RETENTION)
            ])
            .map_err(map_err)?;
    }
    Ok(())
}

fn alias_pinned(conn: &Connection, kind: u16, dropped: u64) -> Result<bool, StorageError> {
    let mut stmt = conn.prepare_cached(LIVE_OUTBOX_SQL).map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    while let Some(row) = rows.next().map_err(map_err)? {
        let payload: Vec<u8> = row.get(1).map_err(map_row_err)?;
        let target_kind = u16::try_from(row.get::<_, i64>(2).map_err(map_row_err)?).unwrap_or(0);
        let target_local = take_u64(row.get::<_, i64>(3).map_err(map_row_err)?);
        let status = u8::try_from(row.get::<_, i64>(6).map_err(map_row_err)?).unwrap_or(u8::MAX);
        if !pins_alias(status) {
            continue;
        }
        if target_kind == kind && target_local == dropped {
            return Ok(true);
        }
        if yomi_storage::payload_refs(&payload, kind, dropped)? {
            return Ok(true);
        }
    }
    Ok(false)
}
