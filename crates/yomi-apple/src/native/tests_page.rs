use std::path::PathBuf;

use yomi_storage::{
    EntityParentWrite, EntityRankWrite, ID_MIGRATIONS, PAGE_KIND_LATEST_SQL, PAGE_KIND_NEWER_SQL,
    PAGE_KIND_OLDER_SQL, PAGE_KIND_RANGE_SQL, PAGE_PARENT_LATEST_SQL, PAGE_PARENT_NEWER_SQL,
    PAGE_PARENT_OLDER_SQL, PAGE_PARENT_RANGE_SQL, PageScan, SCHEMA_VERSION, StoragePort,
    put_order_u64,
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

fn scan(store: &NativeStore, parent: Option<(u16, u64)>, scan: PageScan, limit: u32) -> Vec<u64> {
    let mut seen = Vec::new();
    store
        .read_tx(|rx| {
            rx.visit_page_stamps(3, parent, scan, limit, &mut |local, _, _| {
                seen.push(local);
            })?;
            Ok(())
        })
        .unwrap();
    seen
}

#[test]
fn page_sql_uses_the_v11_covering_rank_index() {
    let mut store = open("plan");
    fill(&mut store, 8);
    let kind = [
        explain(&store, PAGE_KIND_LATEST_SQL, &[3, 4]),
        explain(
            &store,
            PAGE_KIND_OLDER_SQL,
            &[3, put_order_u64(5), put_order_u64(5), 4],
        ),
        explain(
            &store,
            PAGE_KIND_NEWER_SQL,
            &[3, put_order_u64(5), put_order_u64(5), 4],
        ),
        explain(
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
        explain(&store, PAGE_PARENT_LATEST_SQL, &[3, 1, 1, 4]),
        explain(
            &store,
            PAGE_PARENT_OLDER_SQL,
            &[3, 1, 1, put_order_u64(5), put_order_u64(5), 4],
        ),
        explain(
            &store,
            PAGE_PARENT_NEWER_SQL,
            &[3, 1, 1, put_order_u64(5), put_order_u64(5), 4],
        ),
        explain(
            &store,
            PAGE_PARENT_RANGE_SQL,
            &[
                3,
                1,
                1,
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
fn native_store_page_scans_cover_order_ties_and_parents() {
    let mut store = open("scans");
    store
        .write_tx(|tx| {
            let ranks = [0, (1 << 63) - 1, 1 << 63, 1 << 63, u64::MAX - 1, u64::MAX];
            for (index, rank) in ranks.into_iter().enumerate() {
                let local = index as u64 + 1;
                tx.put_entity(
                    3,
                    local,
                    b"m",
                    EntityParentWrite::Set { kind: 1, local: 7 },
                    EntityRankWrite::Set(rank),
                )?;
            }
            tx.put_entity(
                3,
                99,
                b"x",
                EntityParentWrite::Set { kind: 1, local: 8 },
                EntityRankWrite::Set(1 << 63),
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        scan(&store, None, PageScan::Latest, 7),
        vec![6, 5, 99, 4, 3, 2, 1]
    );
    assert_eq!(
        scan(
            &store,
            None,
            PageScan::OlderThan {
                rank: 1 << 63,
                local: 4,
            },
            8,
        ),
        vec![3, 2, 1]
    );
    assert_eq!(
        scan(
            &store,
            None,
            PageScan::NewerThan {
                rank: (1 << 63) - 1,
                local: 2,
            },
            8,
        ),
        vec![3, 4, 99, 5, 6]
    );
    assert_eq!(
        scan(
            &store,
            None,
            PageScan::Between {
                lo_rank: 1 << 63,
                lo_local: 3,
                hi_rank: 1 << 63,
                hi_local: 4,
            },
            8,
        ),
        vec![3, 4]
    );
    assert_eq!(scan(&store, Some((1, 7)), PageScan::Latest, 2), vec![6, 5]);
    assert!(!scan(&store, Some((1, 7)), PageScan::Latest, 8).contains(&99));
}
