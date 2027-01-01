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
