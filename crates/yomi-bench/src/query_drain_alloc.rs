#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::PathBuf;

use yomi_apple::NativeStore;
use yomi_core::WorkingSet;
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{QueryEngine, QuerySpec};
use yomi_storage::{
    EntityParentWrite, EntityRankWrite, ID_MIGRATIONS, SCHEMA_VERSION, StoragePort,
};

use crate::alloc::AllocTag;

const ITEM: EntityKind = EntityKind(1);

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-drain-alloc-{tag}-{}", std::process::id()));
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

fn put(store: &mut NativeStore, local: u64, bytes: &[u8]) {
    store
        .write_tx(|tx| {
            tx.put_entity(
                ITEM.0,
                local,
                bytes,
                EntityParentWrite::Keep,
                EntityRankWrite::Keep,
            )
        })
        .unwrap();
}

fn drain(
    engine: &mut QueryEngine,
    store: &NativeStore,
    ws: &WorkingSet,
    deltas: &mut Vec<yomi_query::Delta>,
) {
    store
        .read_tx(|rx| {
            engine.drain_deltas(ws, rx, deltas)?;
            Ok(())
        })
        .unwrap();
}

fn measure(rows: u64, payload: usize, list: bool) -> u64 {
    let mut store = open(&format!("{rows}-{payload}-{list}"));
    let bytes = vec![b'x'; payload];
    for local in 1..=rows {
        put(&mut store, local, &bytes);
    }
    let mut engine = QueryEngine::new();
    if list {
        engine
            .subscribe(QuerySpec::List {
                kind: ITEM,
                parent: None,
            })
            .unwrap();
    } else {
        engine
            .subscribe(QuerySpec::Key {
                key: EntityKey {
                    kind: ITEM,
                    local_raw: 1,
                },
            })
            .unwrap();
    }
    let ws = WorkingSet::new();
    let mut deltas = Vec::with_capacity(4);
    drain(&mut engine, &store, &ws, &mut deltas);
    let keys: Vec<EntityKey> = (1..=rows)
        .map(|local| EntityKey {
            kind: ITEM,
            local_raw: local,
        })
        .collect();
    engine.mark_dirty(&keys);
    drain(&mut engine, &store, &ws, &mut deltas);
    engine.mark_dirty(&keys);
    let before = AllocTag::Ours.count();
    drain(&mut engine, &store, &ws, &mut deltas);
    let counted = AllocTag::Ours.count() - before;
    assert!(deltas.is_empty());
    counted
}

#[test]
fn native_store_steady_state_drain_alloc_is_bounded() {
    let keyed_small = measure(1, 4, false);
    let keyed_large = measure(1, 4096, false);
    let list_one = measure(1, 4, true);
    let list_many_small = measure(8, 4, true);
    let list_many_large = measure(8, 4096, true);
    // rusqlite and SQLite allocate on a prepared read. The measured count is 7
    // for keyed and list drains, including 2 from `read_tx`, and it does not
    // grow with row count or payload size.
    const DRAIN_ALLOC_BOUND: u64 = 7;
    assert_eq!(keyed_small, keyed_large);
    assert_eq!(list_one, list_many_small);
    assert_eq!(list_many_small, list_many_large);
    assert_eq!(keyed_small, DRAIN_ALLOC_BOUND);
    assert_eq!(list_one, DRAIN_ALLOC_BOUND);
}
