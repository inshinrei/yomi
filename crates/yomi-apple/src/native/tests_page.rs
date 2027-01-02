use std::path::PathBuf;

use yomi_storage::{
    EntityParentWrite, EntityRankWrite, ID_MIGRATIONS, PAGE_KIND_LATEST_SQL, PAGE_KIND_NEWER_SQL,
    PAGE_KIND_OLDER_SQL, PAGE_KIND_RANGE_SQL, PageScan, SCHEMA_VERSION, StoragePort, put_order_u64,
};

use super::store::NativeStore;

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-page-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn open(tag: &str) -> NativeStore {
    let path = scratch(tag);
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

fn fill(store: &mut NativeStore, n: u64) {
    store
        .write_tx(|tx| {
            for local in 1..=n {
                tx.put_entity(
                    3,
                    local,
                    b"m",
                    EntityParentWrite::Keep,
                    EntityRankWrite::Set(local),
                )?;
            }
            Ok(())
        })
        .unwrap();
}

fn explain(store: &NativeStore, sql: &str, binds: &[i64]) -> String {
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

#[test]
fn page_sql_uses_the_v11_covering_rank_index() {
    let mut store = open("plan");
    fill(&mut store, 8);
    let latest = explain(&store, PAGE_KIND_LATEST_SQL, &[3, 4]);
    let older = explain(
        &store,
        PAGE_KIND_OLDER_SQL,
        &[3, put_order_u64(5), put_order_u64(5), 4],
    );
    let newer = explain(
        &store,
        PAGE_KIND_NEWER_SQL,
        &[3, put_order_u64(5), put_order_u64(5), 4],
    );
    let range = explain(
        &store,
        PAGE_KIND_RANGE_SQL,
        &[
            3,
            put_order_u64(2),
            put_order_u64(2),
            put_order_u64(6),
            put_order_u64(6),
            8,
        ],
    );
    for plan in [&latest, &older, &newer, &range] {
        assert!(plan.contains("entity_kind_rank"), "plan: {plan}");
        assert!(!plan.contains("USE TEMP B-TREE"), "plan: {plan}");
    }
}

#[test]
fn native_store_latest_scan_returns_newest_locals() {
    let mut store = open("latest");
    fill(&mut store, 30);
    store
        .read_tx(|rx| {
            let mut seen = Vec::new();
            rx.visit_page_stamps(3, None, PageScan::Latest, 3, &mut |local, _, _| {
                seen.push(local);
            })?;
            assert_eq!(seen, vec![30, 29, 28]);
            assert_eq!(rx.entity_order(3, 12)?, Some((12, 1)));
            Ok(())
        })
        .unwrap();
}
