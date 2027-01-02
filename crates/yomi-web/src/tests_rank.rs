use rusqlite::{Connection, params};
use yomi_storage::{
    ID_MIGRATIONS, LIST_ENTITY_KIND_SQL, LIST_ENTITY_KIND_STAMP_SQL, LIST_ENTITY_PARENT_SQL,
    LIST_ENTITY_PARENT_STAMP_SQL, SCHEMA_VERSION, UPSERT_ENTITY_SQL, USER_VERSION_PRAGMA,
    pragma_assign, put_order_u64, put_u64, take_order_u64, take_u64,
};

#[test]
fn sqlite_v10_upgrades_to_covering_rank_indexes() {
    let conn = Connection::open_in_memory().unwrap();
    apply(&conn, &ID_MIGRATIONS[..10]);
    seed_v10(&conn);
    let before_rows = snapshot_rows(&conn);
    let before_kind = list_order(&conn, None);
    let before_parent = list_order(&conn, Some((9, 3)));
    apply(&conn, &ID_MIGRATIONS[10..]);
    assert_eq!(user_version(&conn), i64::from(SCHEMA_VERSION));
    assert_eq!(snapshot_rows(&conn), before_rows);
    assert_eq!(list_order(&conn, None), before_kind);
    assert_eq!(list_order(&conn, Some((9, 3))), before_parent);
    let kind_stamp = explain_list(&conn, LIST_ENTITY_KIND_STAMP_SQL, &[1, 8]);
    let parent_stamp = explain_list(&conn, LIST_ENTITY_PARENT_STAMP_SQL, &[1, 9, 3, 8]);
    assert_covering(&kind_stamp, "entity_kind_rank");
    assert_covering(&parent_stamp, "entity_parent_rank");
    reject_half_parent(&conn);
}

fn apply(conn: &Connection, steps: &[yomi_storage::Migration]) {
    for step in steps {
        conn.execute_batch(step.sql).unwrap();
        conn.execute_batch(&pragma_assign("user_version", u64::from(step.version)))
            .unwrap();
    }
}

fn seed_v10(conn: &Connection) {
    put(conn, 1, b"a", None, Some(10));
    put(conn, 1, b"a2", None, None);
    put(conn, 2, b"b", None, Some(1 << 63));
    put(conn, 3, b"c", Some((9, 3)), Some(u64::MAX));
    put(conn, 3, b"c2", None, None);
    put(conn, 4, b"d", Some((9, 3)), Some(0));
    put(conn, 5, b"e", Some((9, 3)), Some((1 << 63) - 1));
}

fn put(conn: &Connection, local: u64, bytes: &[u8], parent: Option<(u16, u64)>, rank: Option<u64>) {
    let (parent_mode, parent_kind, parent_local) = match parent {
        None => (0_i64, None, None),
        Some((kind, parent_local)) => (1, Some(i64::from(kind)), Some(put_u64(parent_local))),
    };
    let (rank_mode, rank_value) = match rank {
        None => (0_i64, put_order_u64(local)),
        Some(rank) => (1, put_order_u64(rank)),
    };
    conn.prepare(UPSERT_ENTITY_SQL)
        .unwrap()
        .execute(params![
            1_i64,
            put_u64(local),
            bytes,
            parent_kind,
            parent_local,
            rank_value,
            parent_mode,
            rank_mode,
            put_order_u64(local)
        ])
        .unwrap();
}

type RowSnap = (i64, i64, i64, i64, Option<i64>, Option<i64>, i64, Vec<u8>);

fn snapshot_rows(conn: &Connection) -> Vec<RowSnap> {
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

fn list_order(conn: &Connection, parent: Option<(u16, u64)>) -> Vec<(u64, u64, u64)> {
    match parent {
        None => {
            let mut stmt = conn.prepare(LIST_ENTITY_KIND_SQL).unwrap();
            collect_order(stmt.query(params![1_i64, 8_i64]).unwrap())
        }
        Some((parent_kind, parent_local)) => {
            let mut stmt = conn.prepare(LIST_ENTITY_PARENT_SQL).unwrap();
            collect_order(
                stmt.query(params![
                    1_i64,
                    i64::from(parent_kind),
                    put_u64(parent_local),
                    8_i64
                ])
                .unwrap(),
            )
        }
    }
}

fn collect_order(mut rows: rusqlite::Rows<'_>) -> Vec<(u64, u64, u64)> {
    let mut out = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        out.push((
            take_u64(row.get(0).unwrap()),
            take_order_u64(row.get(3).unwrap()),
            take_u64(row.get(4).unwrap()),
        ));
    }
    out
}

fn user_version(conn: &Connection) -> i64 {
    conn.query_row(USER_VERSION_PRAGMA, [], |row| row.get(0))
        .unwrap()
}

fn explain_list(conn: &Connection, sql: &str, binds: &[i64]) -> String {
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

fn assert_covering(plan: &str, index: &str) {
    assert!(plan.contains(index), "plan: {plan}");
    assert!(plan.contains("COVERING INDEX"), "plan: {plan}");
    assert!(!plan.contains("USE TEMP B-TREE"), "plan: {plan}");
}

fn reject_half_parent(conn: &Connection) {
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
