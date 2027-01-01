#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::PathBuf;

use yomi_apple::NativeStore;
use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{QueryEngine, QuerySpec, apply_and_note};
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

const ITEM: EntityKind = EntityKind(1);

fn key(kind: EntityKind, id: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: id,
    }
}

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-apply-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn drain(engine: &mut QueryEngine) -> Vec<yomi_query::QueryNote> {
    struct Rows;
    impl yomi_query::QueryRows for Rows {
        fn entity_bytes(
            &self,
            _key: EntityKey,
        ) -> Result<Option<Vec<u8>>, yomi_storage::StorageError> {
            Ok(None)
        }
    }
    let ws = yomi_core::WorkingSet::new();
    let mut notes = Vec::new();
    engine.drain_notes(&ws, &Rows, &mut notes).expect("drain");
    notes
}

#[test]
fn native_apply_fills_old_parent_on_move_and_delete() {
    let path = scratch("move");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    let parent_a = key(EntityKind(9), 1);
    let parent_b = key(EntityKind(9), 2);
    let child = key(ITEM, 10);
    store
        .write_tx(|tx| {
            tx.put_entity(
                child.kind.0,
                child.local_raw,
                b"a",
                Some((parent_a.kind.0, parent_a.local_raw)),
            )
        })
        .unwrap();

    let mut engine = QueryEngine::new();
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .unwrap();
    let list_b = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_b),
        })
        .unwrap();
    drain(&mut engine);

    store
        .write_tx(|tx| {
            apply_and_note(
                tx,
                &mut engine,
                &[DbOp::Put {
                    key: child,
                    parent: Some(parent_b),
                    bytes: b"b".to_vec(),
                }],
            )
        })
        .unwrap();
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().any(|note| note.id == list_a));
    assert!(notes.iter().any(|note| note.id == list_b));

    store
        .write_tx(|tx| {
            tx.put_entity(
                child.kind.0,
                child.local_raw,
                b"a",
                Some((parent_a.kind.0, parent_a.local_raw)),
            )
        })
        .unwrap();
    drain(&mut engine);
    store
        .write_tx(|tx| {
            apply_and_note(
                tx,
                &mut engine,
                &[DbOp::Delete {
                    key: child,
                    parent: None,
                }],
            )
        })
        .unwrap();
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, list_a);
}
