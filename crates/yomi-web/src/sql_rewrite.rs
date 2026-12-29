use rusqlite::{Connection, params};
use yomi_storage::{StorageError, put_u64};

use crate::sql::{map_err, map_row_err};

pub(crate) fn rewrite_live(
    conn: &Connection,
    kind: u16,
    dropped: u64,
    winner: u64,
) -> Result<(), StorageError> {
    conn.prepare_cached(yomi_storage::REWRITE_TARGET_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(dropped), put_u64(winner)])
        .map_err(map_err)?;
    conn.prepare_cached(yomi_storage::REWRITE_WAITING_SQL)
        .map_err(map_err)?
        .execute(params![i64::from(kind), put_u64(dropped), put_u64(winner)])
        .map_err(map_err)?;
    let mut stmt = conn
        .prepare_cached(yomi_storage::LIVE_OUTBOX_SQL)
        .map_err(map_err)?;
    let mut rows = stmt.query([]).map_err(map_err)?;
    let mut updates = Vec::new();
    while let Some(row) = rows.next().map_err(map_err)? {
        let seq: i64 = row.get(0).map_err(map_row_err)?;
        let payload: Vec<u8> = row.get(1).map_err(map_row_err)?;
        if let Some(next) = yomi_storage::rewrite_payload(&payload, kind, dropped, winner)? {
            updates.push((seq, next));
        }
    }
    drop(rows);
    drop(stmt);
    for (seq, payload) in updates {
        conn.prepare_cached(yomi_storage::WRITE_PAYLOAD_SQL)
            .map_err(map_err)?
            .execute(params![seq, payload])
            .map_err(map_err)?;
    }
    Ok(())
}
