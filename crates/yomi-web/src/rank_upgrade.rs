use rusqlite::Connection;
use yomi_storage::{
    ID_MIGRATIONS, LIST_ENTITY_KIND_STAMP_SQL, LIST_ENTITY_PARENT_STAMP_SQL, SCHEMA_VERSION,
    StoragePort, USER_VERSION_PRAGMA,
};

use crate::store::WebStore;

/// v10 → v11 upgrade check for the web-store probe.
///
/// Refuses any store whose `user_version` is not 0, so it cannot migrate a
/// real database.
#[doc(hidden)]
pub fn v10_upgrades_to_covering_rank_indexes(store: &mut WebStore) -> Result<(), String> {
    if user_version(store)? != 0 {
        return Err("fail rank store not fresh".to_string());
    }
    store
        .run_migrations(10, &ID_MIGRATIONS[..10])
        .map_err(|err| format!("fail rank migrate v10 {err:?}"))?;
    seed_v10(store)?;
    let before_rows = snapshot_rows(store)?;
    let before_kind = list_order(store, None)?;
    let before_parent = list_order(store, Some((9, 3)))?;
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .map_err(|err| format!("fail rank migrate v11 {err:?}"))?;
    if user_version(store)? != 11 {
        return Err("fail rank user_version".to_string());
    }
    if snapshot_rows(store)? != before_rows {
        return Err("fail rank rows changed".to_string());
    }
    if list_order(store, None)? != before_kind {
        return Err("fail rank kind order".to_string());
    }
    if list_order(store, Some((9, 3)))? != before_parent {
        return Err("fail rank parent order".to_string());
    }
    let kind_stamp = explain_list(store, LIST_ENTITY_KIND_STAMP_SQL, &[1, 8])?;
    let parent_stamp = explain_list(store, LIST_ENTITY_PARENT_STAMP_SQL, &[1, 9, 3, 8])?;
    assert_covering(&kind_stamp, "entity_kind_rank")?;
    assert_covering(&parent_stamp, "entity_parent_rank")?;
    reject_half_parent(store)
}

fn seed_v10(store: &mut WebStore) -> Result<(), String> {
    store
        .write_tx(|tx| {
            tx.put_entity(
                1,
                1,
                b"a",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Set(10),
            )?;
            tx.put_entity(
                1,
                1,
                b"a2",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Keep,
            )?;
            tx.put_entity(
                1,
                2,
                b"b",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Set(1 << 63),
            )?;
            tx.put_entity(
                1,
                3,
                b"c",
                yomi_storage::EntityParentWrite::Set { kind: 9, local: 3 },
                yomi_storage::EntityRankWrite::Set(u64::MAX),
            )?;
            tx.put_entity(
                1,
                3,
                b"c2",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Keep,
            )?;
            tx.put_entity(
                1,
                4,
                b"d",
                yomi_storage::EntityParentWrite::Set { kind: 9, local: 3 },
                yomi_storage::EntityRankWrite::Set(0),
            )?;
            tx.put_entity(
                1,
                5,
                b"e",
                yomi_storage::EntityParentWrite::Set { kind: 9, local: 3 },
                yomi_storage::EntityRankWrite::Set((1 << 63) - 1),
            )?;
            Ok(())
        })
        .map_err(|err| format!("fail rank seed {err:?}"))
}

type RowSnap = (i64, i64, i64, i64, Option<i64>, Option<i64>, i64, Vec<u8>);

fn snapshot_rows(store: &WebStore) -> Result<Vec<RowSnap>, String> {
    let conn = store
        .connection()
        .map_err(|err| format!("fail rank conn {err:?}"))?;
    let mut stmt = conn
        .prepare(
            "SELECT kind, local, rank, rev, parent_kind, parent_local, local_order, bytes
             FROM entity ORDER BY kind, local",
        )
        .map_err(|_| "fail rank snapshot prepare".to_string())?;
    let mut rows = stmt
        .query([])
        .map_err(|_| "fail rank snapshot query".to_string())?;
    let mut out = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|_| "fail rank snapshot row".to_string())?
    {
        out.push((
            row.get(0)
                .map_err(|_| "fail rank snapshot col".to_string())?,
            row.get(1)
                .map_err(|_| "fail rank snapshot col".to_string())?,
            row.get(2)
                .map_err(|_| "fail rank snapshot col".to_string())?,
            row.get(3)
                .map_err(|_| "fail rank snapshot col".to_string())?,
            row.get(4)
                .map_err(|_| "fail rank snapshot col".to_string())?,
            row.get(5)
                .map_err(|_| "fail rank snapshot col".to_string())?,
            row.get(6)
                .map_err(|_| "fail rank snapshot col".to_string())?,
            row.get(7)
                .map_err(|_| "fail rank snapshot col".to_string())?,
        ));
    }
    Ok(out)
}

fn list_order(
    store: &WebStore,
    parent: Option<(u16, u64)>,
) -> Result<Vec<(u64, u64, u64)>, String> {
    store
        .read_tx(|rx| rx.list_entities(1, parent, 8))
        .map(|rows| {
            rows.into_iter()
                .map(|row| (row.local, row.rank, row.rev))
                .collect()
        })
        .map_err(|err| format!("fail rank list {err:?}"))
}

fn user_version(store: &WebStore) -> Result<i64, String> {
    store
        .connection()
        .map_err(|err| format!("fail rank conn {err:?}"))?
        .query_row(USER_VERSION_PRAGMA, [], |row| row.get(0))
        .map_err(|_| "fail rank user_version read".to_string())
}

fn explain_list(store: &WebStore, sql: &str, binds: &[i64]) -> Result<String, String> {
    let conn = store
        .connection()
        .map_err(|err| format!("fail rank conn {err:?}"))?;
    explain_conn(conn, sql, binds)
}

fn explain_conn(conn: &Connection, sql: &str, binds: &[i64]) -> Result<String, String> {
    let query = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn
        .prepare(&query)
        .map_err(|_| "fail rank explain prepare".to_string())?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(binds.iter().copied()))
        .map_err(|_| "fail rank explain query".to_string())?;
    let mut text = String::new();
    while let Some(row) = rows
        .next()
        .map_err(|_| "fail rank explain row".to_string())?
    {
        let detail: String = row
            .get(3)
            .map_err(|_| "fail rank explain col".to_string())?;
        text.push_str(&detail);
        text.push('\n');
    }
    Ok(text)
}

fn assert_covering(plan: &str, index: &str) -> Result<(), String> {
    if plan.contains(index) && plan.contains("COVERING INDEX") && !plan.contains("USE TEMP B-TREE")
    {
        Ok(())
    } else {
        Err(format!("fail rank plan {plan}"))
    }
}

fn reject_half_parent(store: &WebStore) -> Result<(), String> {
    let conn = store
        .connection()
        .map_err(|err| format!("fail rank conn {err:?}"))?;
    let kind_only = conn.execute(
        "INSERT INTO entity (kind, local, bytes, parent_kind, parent_local, rank, rev, local_order)
         VALUES (1, 90, X'00', 9, NULL, 0, 1, 0)",
        [],
    );
    let local_only = conn.execute(
        "INSERT INTO entity (kind, local, bytes, parent_kind, parent_local, rank, rev, local_order)
         VALUES (1, 91, X'00', NULL, 3, 0, 1, 0)",
        [],
    );
    if kind_only.is_ok() {
        return Err("fail rank parent_kind only".to_string());
    }
    if local_only.is_ok() {
        return Err("fail rank parent_local only".to_string());
    }
    Ok(())
}
