use std::path::PathBuf;

use rusqlite::Connection;
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

use super::store::NativeStore;

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-parent-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn sqlite_v8_upgrades_to_entity_parent() {
    let path = scratch("v8");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store.run_migrations(8, &ID_MIGRATIONS[..8]).unwrap();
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
    assert_eq!(
        store
            .read_tx(|rx| rx.entity_bytes(1, 7))
            .unwrap()
            .as_deref(),
        Some(b"old".as_slice())
    );
    assert_eq!(store.read_tx(|rx| rx.entity_parent(1, 7)).unwrap(), None);
    store
        .write_tx(|tx| {
            tx.put_entity(
                1,
                7,
                b"new",
                yomi_storage::EntityParentWrite::Set { kind: 9, local: 3 },
                yomi_storage::EntityRankWrite::Keep,
            )
        })
        .unwrap();
    assert_eq!(
        store.read_tx(|rx| rx.entity_parent(1, 7)).unwrap(),
        Some((9, 3))
    );
}
