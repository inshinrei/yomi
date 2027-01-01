use yomi_core::{CachedRow, DbOp, WorkingSet};
use yomi_id::EntityKind;
use yomi_storage::StorageError;

use crate::test_rows::{MemRows, drain, key};
use crate::{MAX_QUERIES, QueryEngine, QuerySpec};

const ITEM: EntityKind = EntityKind(1);
const OTHER: EntityKind = EntityKind(2);
const LIST: EntityKind = EntityKind(3);

fn ids(deltas: &[crate::Delta]) -> Vec<crate::QueryId> {
    deltas.iter().map(|delta| delta.query_id).collect()
}

#[test]
fn unrelated_kind_marks_zero_bits_and_emits_zero_notes() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .expect("list");
    engine
        .subscribe(QuerySpec::Key { key: key(ITEM, 1) })
        .expect("key");
    drain(&mut engine, &ws, &rows);

    engine.mark_dirty(&[key(OTHER, 1), key(OTHER, 9)]);
    engine.note_ops(&[DbOp::Delete { key: key(OTHER, 2) }]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
}

#[test]
fn burst_of_500_events_emits_one_note_per_affected_query() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let mut rows = MemRows::new();
    let watched = key(ITEM, 1);
    ws.upsert(watched, CachedRow::from_slice(b"v"));
    rows.put(watched, b"v");
    let list = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    let keyed = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key");
    let idle = engine
        .subscribe(QuerySpec::List {
            kind: OTHER,
            parent: None,
        })
        .expect("idle");
    drain(&mut engine, &ws, &rows);

    let mut ops = Vec::new();
    for i in 0..500 {
        if i % 2 == 0 {
            let row = key(LIST, i as u64);
            rows.put(row, b"row");
            ops.push(DbOp::Put {
                key: row,
                parent: yomi_core::ParentWrite::Keep,
                rank: yomi_core::RankWrite::Keep,
                bytes: b"row".to_vec(),
            });
        } else {
            ws.upsert(watched, CachedRow::from_slice(b"v2"));
            rows.put(watched, b"v2");
            ops.push(DbOp::Put {
                key: watched,
                parent: yomi_core::ParentWrite::Keep,
                rank: yomi_core::RankWrite::Keep,
                bytes: b"v2".to_vec(),
            });
        }
    }
    engine.note_ops(&ops);
    let deltas = drain(&mut engine, &ws, &rows);
    assert_eq!(deltas.len(), 2);
    let got = ids(&deltas);
    assert!(got.contains(&list));
    assert!(got.contains(&keyed));
    assert!(!got.contains(&idle));
    assert!(drain(&mut engine, &ws, &rows).is_empty());
}

#[test]
fn reused_bit_does_not_inherit_stale_dirty_or_interest() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let mut rows = MemRows::new();
    let stale = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .expect("stale");
    drain(&mut engine, &ws, &rows);
    engine.mark_dirty(&[key(ITEM, 1)]);
    engine.unsubscribe(stale);

    let live = engine
        .subscribe(QuerySpec::List {
            kind: OTHER,
            parent: None,
        })
        .expect("live");
    let first = drain(&mut engine, &ws, &rows);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].query_id, live);

    engine.mark_dirty(&[key(ITEM, 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    rows.put(key(OTHER, 4), b"o");
    engine.mark_dirty(&[key(OTHER, 4)]);
    let deltas = drain(&mut engine, &ws, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, live);
}

#[test]
fn keyed_query_is_notified_only_for_its_key() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let mut rows = MemRows::new();
    let watched = key(ITEM, 1);
    ws.upsert(watched, CachedRow::from_slice(b"a"));
    rows.put(watched, b"a");
    let id = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key");
    drain(&mut engine, &ws, &rows);

    engine.mark_dirty(&[key(ITEM, 2), key(OTHER, 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    ws.upsert(watched, CachedRow::from_slice(b"b"));
    rows.put(watched, b"b");
    engine.mark_dirty(&[watched]);
    let deltas = drain(&mut engine, &ws, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, id);
}

#[test]
fn list_query_is_notified_by_kind() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let mut rows = MemRows::new();
    let list = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &ws, &rows);

    engine.mark_dirty(&[key(OTHER, 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    rows.put(key(LIST, 8), b"n");
    engine.mark_dirty(&[key(LIST, 8)]);
    let deltas = drain(&mut engine, &ws, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, list);
}

#[test]
fn indexes_are_empty_after_every_query_unsubscribes() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    let mut live = Vec::new();
    for i in 0..8 {
        live.push(
            engine
                .subscribe(QuerySpec::List {
                    kind: EntityKind(10 + i),
                    parent: None,
                })
                .expect("list"),
        );
        live.push(
            engine
                .subscribe(QuerySpec::Key {
                    key: key(ITEM, u64::from(i)),
                })
                .expect("key"),
        );
    }
    drain(&mut engine, &ws, &rows);
    for id in live {
        engine.unsubscribe(id);
    }
    engine.mark_dirty(&[key(ITEM, 0), key(LIST, 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
    assert!(engine.indexes_are_empty());
}

#[test]
fn interest_indexes_stay_bounded_across_unique_key_churn() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let mut rows = MemRows::new();
    for i in 0..1_000 {
        let watched = key(ITEM, i);
        let id = engine
            .subscribe(QuerySpec::Key { key: watched })
            .expect("churn");
        drain(&mut engine, &ws, &rows);
        engine.unsubscribe(id);
        assert!(engine.indexes_are_empty());
    }
    let watched = key(ITEM, 7);
    ws.upsert(watched, CachedRow::from_slice(b"live"));
    rows.put(watched, b"live");
    let id = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("live");
    drain(&mut engine, &ws, &rows);
    ws.upsert(watched, CachedRow::from_slice(b"next"));
    rows.put(watched, b"next");
    engine.mark_dirty(&[watched]);
    let deltas = drain(&mut engine, &ws, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, id);
    assert_eq!(deltas[0].upserted[0].value.as_slice(), b"next");
}

#[test]
fn drain_error_keeps_dirty_queries_pending() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let mut rows = MemRows::new();
    let first = key(ITEM, 1);
    let second = key(ITEM, 2);
    let id_a = engine.subscribe(QuerySpec::Key { key: first }).expect("a");
    let id_b = engine.subscribe(QuerySpec::Key { key: second }).expect("b");
    drain(&mut engine, &ws, &rows);
    rows.put(first, b"a2");
    rows.put(second, b"b2");
    engine.mark_dirty(&[first, second]);
    rows.fail_key(second);
    let mut deltas = Vec::new();
    assert_eq!(
        engine.drain_deltas(&ws, &rows, &mut deltas),
        Err(StorageError::Io)
    );
    assert!(deltas.is_empty());

    rows.clear_fail();
    engine.drain_deltas(&ws, &rows, &mut deltas).expect("retry");
    assert_eq!(deltas.len(), 2);
    assert!(deltas.iter().any(|delta| delta.query_id == id_a));
    assert!(deltas.iter().any(|delta| delta.query_id == id_b));
}

#[test]
fn full_capacity_kind_and_key_lookup_survives_middle_removes() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let mut rows = MemRows::new();

    let lists: Vec<_> = (0..MAX_QUERIES)
        .map(|i| {
            engine
                .subscribe(QuerySpec::List {
                    kind: EntityKind(i as u16),
                    parent: None,
                })
                .expect("list cap")
        })
        .collect();
    drain(&mut engine, &ws, &rows);
    for (i, id) in lists.iter().enumerate() {
        rows.put(key(EntityKind(i as u16), 1), b"x");
        engine.mark_dirty(&[key(EntityKind(i as u16), 1)]);
        let deltas = drain(&mut engine, &ws, &rows);
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].query_id, *id);
    }
    engine.unsubscribe(lists[MAX_QUERIES / 2]);
    engine.mark_dirty(&[key(EntityKind((MAX_QUERIES / 2) as u16), 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
    rows.put(key(EntityKind(0), 2), b"y");
    engine.mark_dirty(&[key(EntityKind(0), 2)]);
    assert_eq!(drain(&mut engine, &ws, &rows)[0].query_id, lists[0]);
    rows.put(key(EntityKind((MAX_QUERIES - 1) as u16), 2), b"z");
    engine.mark_dirty(&[key(EntityKind((MAX_QUERIES - 1) as u16), 2)]);
    assert_eq!(
        drain(&mut engine, &ws, &rows)[0].query_id,
        lists[MAX_QUERIES - 1]
    );
    for id in lists {
        engine.unsubscribe(id);
    }

    let keyed: Vec<_> = (0..MAX_QUERIES)
        .map(|i| {
            engine
                .subscribe(QuerySpec::Key {
                    key: key(ITEM, i as u64),
                })
                .expect("key cap")
        })
        .collect();
    drain(&mut engine, &ws, &rows);
    for (i, id) in keyed.iter().enumerate() {
        rows.put(key(ITEM, i as u64), b"k");
        engine.mark_dirty(&[key(ITEM, i as u64)]);
        let deltas = drain(&mut engine, &ws, &rows);
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].query_id, *id);
    }
    engine.unsubscribe(keyed[MAX_QUERIES / 2]);
    engine.mark_dirty(&[key(ITEM, (MAX_QUERIES / 2) as u64)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
    rows.put(key(ITEM, 0), b"k2");
    engine.mark_dirty(&[key(ITEM, 0)]);
    assert_eq!(drain(&mut engine, &ws, &rows)[0].query_id, keyed[0]);
    rows.put(key(ITEM, (MAX_QUERIES - 1) as u64), b"k3");
    engine.mark_dirty(&[key(ITEM, (MAX_QUERIES - 1) as u64)]);
    assert_eq!(
        drain(&mut engine, &ws, &rows)[0].query_id,
        keyed[MAX_QUERIES - 1]
    );
}

#[test]
fn filling_the_query_cap_still_works_after_index_rebuild() {
    let mut engine = QueryEngine::new();
    let ids: Vec<_> = (0..MAX_QUERIES)
        .map(|i| {
            engine
                .subscribe(QuerySpec::Key {
                    key: key(ITEM, i as u64),
                })
                .expect("cap")
        })
        .collect();
    for id in ids {
        engine.unsubscribe(id);
    }
    assert!(engine.indexes_are_empty());
    for i in 0..MAX_QUERIES {
        engine
            .subscribe(QuerySpec::List {
                kind: EntityKind(i as u16),
                parent: None,
            })
            .expect("refill");
    }
}
