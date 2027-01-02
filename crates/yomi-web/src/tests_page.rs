use rusqlite::{Connection, params};
use yomi_storage::{
    ID_MIGRATIONS, PAGE_KIND_LATEST_SQL, PAGE_KIND_NEWER_SQL, PAGE_KIND_OLDER_SQL,
    PAGE_KIND_RANGE_SQL, PAGE_PARENT_LATEST_SQL, PAGE_PARENT_NEWER_SQL, PAGE_PARENT_OLDER_SQL,
    PAGE_PARENT_RANGE_SQL, SCHEMA_VERSION, UPSERT_ENTITY_SQL, put_order_u64, put_u64,
};

#[test]
fn page_sql_uses_covering_rank_indexes() {
    let conn = open();
    seed(&conn);
    let kind = [
        explain(&conn, PAGE_KIND_LATEST_SQL, &[3, 4]),
        explain(
            &conn,
            PAGE_KIND_OLDER_SQL,
            &[3, put_order_u64(5), put_order_u64(5), 4],
        ),
        explain(
            &conn,
            PAGE_KIND_NEWER_SQL,
            &[3, put_order_u64(5), put_order_u64(5), 4],
        ),
        explain(
            &conn,
            PAGE_KIND_RANGE_SQL,
            &[
                3,
                put_order_u64(2),
                put_order_u64(2),
                put_order_u64(6),
                put_order_u64(6),
                8,
            ],
        ),
    ];
    for plan in &kind {
        assert!(
            plan.contains("COVERING INDEX entity_kind_rank"),
            "plan: {plan}"
        );
        assert!(!plan.contains("USE TEMP B-TREE"), "plan: {plan}");
    }
    let parent = [
        explain(&conn, PAGE_PARENT_LATEST_SQL, &[3, 1, 7, 4]),
        explain(
            &conn,
            PAGE_PARENT_OLDER_SQL,
            &[3, 1, 7, put_order_u64(5), put_order_u64(5), 4],
        ),
        explain(
            &conn,
            PAGE_PARENT_NEWER_SQL,
            &[3, 1, 7, put_order_u64(5), put_order_u64(5), 4],
        ),
        explain(
            &conn,
            PAGE_PARENT_RANGE_SQL,
            &[
                3,
                1,
                7,
                put_order_u64(2),
                put_order_u64(2),
                put_order_u64(6),
                put_order_u64(6),
                8,
            ],
        ),
    ];
    for plan in &parent {
        assert!(
            plan.contains("COVERING INDEX entity_parent_rank"),
            "plan: {plan}"
        );
        assert!(!plan.contains("USE TEMP B-TREE"), "plan: {plan}");
    }
}

#[test]
fn page_sql_orders_ties_high_ranks_and_parents() {
    let conn = open();
    let ranks = [0, (1 << 63) - 1, 1 << 63, 1 << 63, u64::MAX - 1, u64::MAX];
    for (index, rank) in ranks.into_iter().enumerate() {
        put(&conn, 3, index as u64 + 1, Some((1, 7)), rank);
    }
    put(&conn, 3, 99, Some((1, 8)), 1 << 63);
    assert_eq!(
        locals(&conn, PAGE_KIND_LATEST_SQL, &[3, 7]),
        vec![6, 5, 99, 4, 3, 2, 1]
    );
    assert_eq!(
        locals(
            &conn,
            PAGE_KIND_OLDER_SQL,
            &[3, put_order_u64(1 << 63), put_order_u64(4), 8],
        ),
        vec![3, 2, 1]
    );
    assert_eq!(
        locals(
            &conn,
            PAGE_KIND_NEWER_SQL,
            &[3, put_order_u64((1 << 63) - 1), put_order_u64(2), 8],
        ),
        vec![3, 4, 99, 5, 6]
    );
    assert_eq!(
        locals(
            &conn,
            PAGE_KIND_RANGE_SQL,
            &[
                3,
                put_order_u64(1 << 63),
                put_order_u64(3),
                put_order_u64(1 << 63),
                put_order_u64(4),
                8,
            ],
        ),
        vec![3, 4]
    );
    assert_eq!(
        locals(&conn, PAGE_PARENT_LATEST_SQL, &[3, 1, 7, 2]),
        vec![6, 5]
    );
    assert!(!locals(&conn, PAGE_PARENT_LATEST_SQL, &[3, 1, 7, 8]).contains(&99));
}

fn open() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    for step in ID_MIGRATIONS {
        conn.execute_batch(step.sql).unwrap();
    }
    conn.pragma_update(None, "user_version", i64::from(SCHEMA_VERSION))
        .unwrap();
    conn
}

fn seed(conn: &Connection) {
    for local in 1..=8 {
        put(conn, 3, local, Some((1, 7)), local);
    }
}

fn put(conn: &Connection, kind: u16, local: u64, parent: Option<(u16, u64)>, rank: u64) {
    let (parent_kind, parent_local) = match parent {
        Some((kind, local)) => (Some(i64::from(kind)), Some(put_u64(local))),
        None => (None, None),
    };
    conn.execute(
        UPSERT_ENTITY_SQL,
        params![
            i64::from(kind),
            put_u64(local),
            b"m".as_slice(),
            parent_kind,
            parent_local,
            put_order_u64(rank),
            1i64,
            1i64,
            put_order_u64(local),
        ],
    )
    .unwrap();
}

fn explain(conn: &Connection, sql: &str, binds: &[i64]) -> String {
    let query = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn.prepare(&query).unwrap();
    let mut rows = stmt.query(params_from_iter(binds)).unwrap();
    let mut text = String::new();
    while let Some(row) = rows.next().unwrap() {
        let detail: String = row.get(3).unwrap();
        text.push_str(&detail);
        text.push('\n');
    }
    text
}

fn locals(conn: &Connection, sql: &str, binds: &[i64]) -> Vec<u64> {
    let mut stmt = conn.prepare(sql).unwrap();
    let mut rows = stmt.query(params_from_iter(binds)).unwrap();
    let mut out = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        let local: i64 = row.get(0).unwrap();
        out.push(yomi_storage::take_u64(local));
    }
    out
}

fn params_from_iter(binds: &[i64]) -> impl rusqlite::Params + '_ {
    rusqlite::params_from_iter(binds.iter().copied())
}
