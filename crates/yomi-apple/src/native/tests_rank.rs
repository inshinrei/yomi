use std::path::PathBuf;

use rusqlite::Connection;
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

use super::store::NativeStore;

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-rank-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn sqlite_v9_upgrades_to_entity_rank() {
    let path = scratch("v9");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store.run_migrations(9, &ID_MIGRATIONS[..9]).unwrap();
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO entity (kind, local, bytes) VALUES (1, 7, ?1)",
            [b"old".as_slice()],
        )
        .unwrap();
    }
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    let rows = store.read_tx(|rx| rx.list_entities(1, None, 8)).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].local, 7);
    assert_eq!(rows[0].rank, 7);
    assert_eq!(rows[0].bytes.as_slice(), b"old");
    assert_eq!(rows[0].rev, 1);
}

#[test]
fn sqlite_rank_order_follows_u64() {
    let path = scratch("order");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    let ranks = [0_u64, 1, (1 << 63) - 1, 1 << 63, u64::MAX];
    store
        .write_tx(|tx| {
            for (index, rank) in ranks.iter().enumerate() {
                tx.put_entity(
                    1,
                    index as u64 + 1,
                    b"r",
                    yomi_storage::EntityParentWrite::Keep,
                    yomi_storage::EntityRankWrite::Set(*rank),
                )?;
            }
            Ok(())
        })
        .unwrap();
    let rows = store.read_tx(|rx| rx.list_entities(1, None, 8)).unwrap();
    let got: Vec<u64> = rows.iter().map(|row| row.rank).collect();
    assert_eq!(got, ranks);
}

#[test]
fn sqlite_list_plans_use_the_rank_index() {
    let path = scratch("plan");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
        .write_tx(|tx| {
            tx.put_entity(
                1,
                1,
                b"a",
                yomi_storage::EntityParentWrite::Set { kind: 9, local: 3 },
                yomi_storage::EntityRankWrite::Keep,
            )?;
            tx.put_entity(
                1,
                2,
                b"b",
                yomi_storage::EntityParentWrite::Set { kind: 9, local: 3 },
                yomi_storage::EntityRankWrite::Set(4),
            )?;
            Ok(())
        })
        .unwrap();
    let kind_plan = explain_list(&store, yomi_storage::LIST_ENTITY_KIND_SQL, &[1, 8]);
    let parent_plan = explain_list(&store, yomi_storage::LIST_ENTITY_PARENT_SQL, &[1, 9, 3, 8]);
    let kind_stamp = explain_list(&store, yomi_storage::LIST_ENTITY_KIND_STAMP_SQL, &[1, 8]);
    let parent_stamp = explain_list(
        &store,
        yomi_storage::LIST_ENTITY_PARENT_STAMP_SQL,
        &[1, 9, 3, 8],
    );
    assert!(
        kind_plan.contains("entity_kind_rank"),
        "kind plan: {kind_plan}"
    );
    assert!(
        parent_plan.contains("entity_parent_rank"),
        "parent plan: {parent_plan}"
    );
    assert!(
        !kind_plan.contains("USE TEMP B-TREE"),
        "kind plan: {kind_plan}"
    );
    assert!(
        !parent_plan.contains("USE TEMP B-TREE"),
        "parent plan: {parent_plan}"
    );
    assert!(
        kind_stamp.contains("entity_kind_rank") && kind_stamp.contains("COVERING INDEX"),
        "kind stamp plan: {kind_stamp}"
    );
    assert!(
        parent_stamp.contains("entity_parent_rank") && parent_stamp.contains("COVERING INDEX"),
        "parent stamp plan: {parent_stamp}"
    );
    assert!(
        !kind_stamp.contains("USE TEMP B-TREE"),
        "kind stamp plan: {kind_stamp}"
    );
    assert!(
        !parent_stamp.contains("USE TEMP B-TREE"),
        "parent stamp plan: {parent_stamp}"
    );
}

#[test]
fn sqlite_v10_upgrades_to_covering_rank_indexes() {
    let path = scratch("v10");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store.run_migrations(10, &ID_MIGRATIONS[..10]).unwrap();
    seed_v10(&mut store);
    let before_rows = snapshot_rows(&store);
    let before_kind = list_order(&store, None);
    let before_parent = list_order(&store, Some((9, 3)));
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    assert_eq!(user_version(&store), 11);
    assert_eq!(snapshot_rows(&store), before_rows);
    assert_eq!(list_order(&store, None), before_kind);
    assert_eq!(list_order(&store, Some((9, 3))), before_parent);
    let kind_stamp = explain_list(&store, yomi_storage::LIST_ENTITY_KIND_STAMP_SQL, &[1, 8]);
    let parent_stamp = explain_list(
        &store,
        yomi_storage::LIST_ENTITY_PARENT_STAMP_SQL,
        &[1, 9, 3, 8],
    );
    assert_covering(&kind_stamp, "entity_kind_rank");
    assert_covering(&parent_stamp, "entity_parent_rank");
    reject_half_parent(&store);
}

fn seed_v10(store: &mut NativeStore) {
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
        .unwrap();
}

type RowSnap = (i64, i64, i64, i64, Option<i64>, Option<i64>, i64, Vec<u8>);

fn snapshot_rows(store: &NativeStore) -> Vec<RowSnap> {
    let conn = store.connection().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT kind, local, rank, rev, parent_kind, parent_local, local_order, bytes
             FROM entity ORDER BY kind, local",
        )
        .unwrap();
    let mut rows = stmt.query([]).unwrap();
    let mut out = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        out.push((
            row.get(0).unwrap(),
            row.get(1).unwrap(),
            row.get(2).unwrap(),
            row.get(3).unwrap(),
            row.get(4).unwrap(),
            row.get(5).unwrap(),
            row.get(6).unwrap(),
            row.get(7).unwrap(),
        ));
    }
    out
}

fn list_order(store: &NativeStore, parent: Option<(u16, u64)>) -> Vec<(u64, u64, u64)> {
    store
        .read_tx(|rx| rx.list_entities(1, parent, 8))
        .unwrap()
        .into_iter()
        .map(|row| (row.local, row.rank, row.rev))
        .collect()
}

fn user_version(store: &NativeStore) -> i64 {
    store
        .connection()
        .unwrap()
        .query_row(yomi_storage::USER_VERSION_PRAGMA, [], |row| row.get(0))
        .unwrap()
}

fn assert_covering(plan: &str, index: &str) {
    assert!(plan.contains(index), "plan: {plan}");
    assert!(plan.contains("COVERING INDEX"), "plan: {plan}");
    assert!(!plan.contains("USE TEMP B-TREE"), "plan: {plan}");
}

fn reject_half_parent(store: &NativeStore) {
    let conn = store.connection().unwrap();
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
    assert!(kind_only.is_err(), "parent_kind without parent_local");
    assert!(local_only.is_err(), "parent_local without parent_kind");
}

fn explain_list(store: &NativeStore, sql: &str, binds: &[i64]) -> String {
    let conn = store.connection().unwrap();
    let query = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn.prepare(&query).unwrap();
    let mut rows = stmt
        .query(rusqlite::params_from_iter(binds.iter().copied()))
        .unwrap();
    let mut text = String::new();
    while let Some(row) = rows.next().unwrap() {
        let detail: String = row.get(3).unwrap();
        text.push_str(&detail);
        text.push('\n');
    }
    text
}
