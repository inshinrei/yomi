use yomi_core::WorkingSet;
use yomi_id::EntityKind;

use crate::test_rows::{MemRows, drain, key, only};
use crate::{MAX_QUERIES, QueryEngine, QuerySpec};

const ITEM: EntityKind = EntityKind(1);
const LIST: EntityKind = EntityKind(3);
const MAX_GENERATION: u32 = 0x00ff_ffff;

fn put_ws(ws: &mut WorkingSet, key: yomi_id::EntityKey, bytes: &[u8]) {
    ws.upsert(key, yomi_core::CachedRow::from_slice(bytes));
}

fn upserted(delta: &crate::Delta, local: u64) -> Option<&[u8]> {
    delta
        .upserted
        .iter()
        .find(|row| row.local == local)
        .map(|row| row.value.as_slice())
}

#[test]
fn keyed_and_list_agree_before_and_after_commit() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"kept");
    let list = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    let keyed = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 2) })
        .expect("key");
    drain(&mut engine, &rows);

    put_ws(&mut ws, key(LIST, 2), b"new");
    engine.mark_dirty(&[key(LIST, 2)]);
    assert!(drain(&mut engine, &rows).is_empty());
    assert_eq!(engine.painted_ids(list), Some([1].as_slice()));
    assert_eq!(engine.painted_ids(keyed), Some([].as_slice()));

    rows.put(key(LIST, 2), b"new");
    engine.mark_dirty(&[key(LIST, 2)]);
    let deltas = drain(&mut engine, &rows);
    assert_eq!(deltas.len(), 2);
    assert_eq!(
        deltas
            .iter()
            .find(|delta| delta.query_id == keyed)
            .and_then(|delta| upserted(delta, 2)),
        Some(b"new".as_slice())
    );
    assert_eq!(
        deltas
            .iter()
            .find(|delta| delta.query_id == list)
            .and_then(|delta| upserted(delta, 2)),
        Some(b"new".as_slice())
    );
}

#[test]
fn exhausted_generation_retires_one_bit_and_leaves_the_rest() {
    let mut engine = QueryEngine::new();
    let first = engine
        .subscribe(QuerySpec::Key { key: key(ITEM, 1) })
        .expect("first");
    let bit = first.test_bit();
    engine.unsubscribe(first);
    engine.seed_generation(bit, MAX_GENERATION);

    let reused = engine
        .subscribe(QuerySpec::Key { key: key(ITEM, 1) })
        .expect("retired bit skipped");
    assert_ne!(reused.test_bit(), bit);
    let other = engine
        .subscribe(QuerySpec::Key { key: key(ITEM, 2) })
        .expect("other bit");
    assert_ne!(other.test_bit(), bit);

    engine.unsubscribe(reused);
    engine.unsubscribe(other);
    let mut ids = Vec::new();
    for i in 0..(MAX_QUERIES - 1) {
        ids.push(
            engine
                .subscribe(QuerySpec::Key {
                    key: key(ITEM, 100 + i as u64),
                })
                .expect("remaining capacity"),
        );
    }
    assert_eq!(
        engine.subscribe(QuerySpec::Key {
            key: key(ITEM, 999)
        }),
        Err(crate::QueryError::Full)
    );
}

#[test]
fn noop_dirty_leaves_version_unchanged() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"same");
    let id = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    let snap = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(snap.version, 1);
    assert_eq!(engine.version_of(id), Some(1));

    engine.mark_dirty(&[key(LIST, 1)]);
    assert!(drain(&mut engine, &rows).is_empty());
    assert_eq!(engine.version_of(id), Some(1));

    rows.put(key(LIST, 1), b"changed");
    engine.mark_dirty(&[key(LIST, 1)]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(delta.version, 2);
    assert_eq!(engine.version_of(id), Some(2));
}

#[test]
fn stale_working_set_does_not_override_newer_committed_bytes() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let mut rows = MemRows::new();
    let stored = key(LIST, 2);
    rows.put(stored, b"committed-new");
    let list = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    let keyed = engine
        .subscribe(QuerySpec::Key { key: stored })
        .expect("key");
    drain(&mut engine, &rows);

    put_ws(&mut ws, stored, b"cached-old");
    rows.put(stored, b"committed-newer");
    engine.mark_dirty(&[stored]);
    let deltas = drain(&mut engine, &rows);
    assert_eq!(deltas.len(), 2);
    assert_eq!(
        deltas
            .iter()
            .find(|delta| delta.query_id == keyed)
            .and_then(|delta| upserted(delta, 2)),
        Some(b"committed-newer".as_slice())
    );
    assert_eq!(
        deltas
            .iter()
            .find(|delta| delta.query_id == list)
            .and_then(|delta| upserted(delta, 2)),
        Some(b"committed-newer".as_slice())
    );
}
