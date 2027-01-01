use yomi_core::{DbOp, ParentWrite};
use yomi_id::EntityKind;

use crate::test_rows::{MemRows, drain, key};
use crate::{AppliedOp, MAX_QUERIES, QueryEngine, QuerySpec};

const ITEM: EntityKind = EntityKind(1);
const OTHER: EntityKind = EntityKind(2);

fn drain_rows(engine: &mut QueryEngine, rows: &MemRows) -> Vec<crate::Delta> {
    drain(engine, rows)
}

fn note_set(
    engine: &mut QueryEngine,
    child: yomi_id::EntityKey,
    parent: yomi_id::EntityKey,
    previous: Option<yomi_id::EntityKey>,
) {
    engine.note_applied(&[AppliedOp {
        key: child,
        write: ParentWrite::Set(parent),
        rank: yomi_core::RankWrite::Keep,
        previous,
        delete: false,
    }]);
}

#[test]
fn parent_scoped_list_ignores_the_same_kind_under_another_parent() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let parent_a = key(EntityKind(9), 1);
    let parent_b = key(EntityKind(9), 2);
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .expect("a");
    let list_b = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_b),
        })
        .expect("b");
    drain_rows(&mut engine, &rows);

    rows.put_ranked(key(ITEM, 10), Some(parent_b), 10, b"b");
    note_set(&mut engine, key(ITEM, 10), parent_b, None);
    let deltas = drain_rows(&mut engine, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, list_b);

    rows.put_ranked(key(ITEM, 11), Some(parent_a), 11, b"a");
    note_set(&mut engine, key(ITEM, 11), parent_a, None);
    let deltas = drain_rows(&mut engine, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, list_a);
}

#[test]
fn kind_wide_list_sees_writes_under_both_parents() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let parent_a = key(EntityKind(9), 1);
    let parent_b = key(EntityKind(9), 2);
    let wide = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .expect("wide");
    drain_rows(&mut engine, &rows);

    rows.put_ranked(key(ITEM, 10), Some(parent_a), 10, b"a");
    note_set(&mut engine, key(ITEM, 10), parent_a, None);
    assert_eq!(drain_rows(&mut engine, &rows)[0].query_id, wide);
    rows.put_ranked(key(ITEM, 11), Some(parent_b), 11, b"b");
    note_set(&mut engine, key(ITEM, 11), parent_b, None);
    assert_eq!(drain_rows(&mut engine, &rows)[0].query_id, wide);
}

#[test]
fn move_between_parents_dirties_old_and_new_lists() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let parent_a = key(EntityKind(9), 1);
    let parent_b = key(EntityKind(9), 2);
    let child = key(ITEM, 10);
    rows.put_ranked(child, Some(parent_a), 10, b"c");
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .expect("a");
    let list_b = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_b),
        })
        .expect("b");
    drain_rows(&mut engine, &rows);

    rows.put_ranked(child, Some(parent_b), 10, b"c");
    note_set(&mut engine, child, parent_b, Some(parent_a));
    let deltas = drain_rows(&mut engine, &rows);
    assert_eq!(deltas.len(), 2);
    assert!(deltas.iter().any(|delta| delta.query_id == list_a));
    assert!(deltas.iter().any(|delta| delta.query_id == list_b));
}

#[test]
fn parent_scoped_list_sees_delete_of_its_child() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let parent_a = key(EntityKind(9), 1);
    let child = key(ITEM, 10);
    rows.put_ranked(child, Some(parent_a), 10, b"c");
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .expect("a");
    drain_rows(&mut engine, &rows);

    rows.delete(child);
    engine.note_applied(&[AppliedOp {
        key: child,
        write: ParentWrite::Keep,
        rank: yomi_core::RankWrite::Keep,
        previous: Some(parent_a),
        delete: true,
    }]);
    let deltas = drain_rows(&mut engine, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, list_a);
    assert_eq!(deltas[0].removed.as_slice(), &[10]);
}

#[test]
fn mark_dirty_dirties_every_parent_list_of_that_kind() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let parent_a = key(EntityKind(9), 1);
    let parent_b = key(EntityKind(9), 2);
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .expect("a");
    let list_b = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_b),
        })
        .expect("b");
    drain_rows(&mut engine, &rows);

    rows.put_ranked(key(ITEM, 10), Some(parent_a), 10, b"a");
    rows.put_ranked(key(ITEM, 11), Some(parent_b), 11, b"b");
    engine.mark_dirty(&[key(ITEM, 10)]);
    let deltas = drain_rows(&mut engine, &rows);
    assert_eq!(deltas.len(), 2);
    assert!(deltas.iter().any(|delta| delta.query_id == list_a));
    assert!(deltas.iter().any(|delta| delta.query_id == list_b));
}

#[test]
fn delete_with_unknown_parent_dirties_parent_scoped_lists() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let parent_a = key(EntityKind(9), 1);
    let child = key(ITEM, 10);
    rows.put_ranked(child, Some(parent_a), 10, b"c");
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .expect("a");
    drain_rows(&mut engine, &rows);

    rows.delete(child);
    engine.note_ops(&[DbOp::Delete { key: child }]);
    let deltas = drain_rows(&mut engine, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, list_a);
}

#[test]
fn unknown_parent_on_an_unrelated_kind_marks_zero_bits() {
    let mut engine = QueryEngine::new();
    let rows = MemRows::new();
    engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(key(EntityKind(9), 1)),
        })
        .expect("a");
    drain_rows(&mut engine, &rows);

    engine.mark_dirty(&[key(OTHER, 1)]);
    assert!(drain_rows(&mut engine, &rows).is_empty());
    engine.note_ops(&[DbOp::Delete { key: key(OTHER, 2) }]);
    assert!(drain_rows(&mut engine, &rows).is_empty());
}

#[test]
fn shared_interest_keeps_the_remaining_subscriber() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let parent = key(EntityKind(9), 1);
    let watched = key(ITEM, 7);

    let list_one = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .expect("list one");
    let list_two = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .expect("list two");
    drain_rows(&mut engine, &rows);
    engine.unsubscribe(list_one);
    rows.put(watched, b"x");
    engine.note_ops(&[DbOp::Put {
        key: watched,
        parent: yomi_core::ParentWrite::Keep,
        rank: yomi_core::RankWrite::Keep,
        bytes: b"x".to_vec(),
    }]);
    let deltas = drain_rows(&mut engine, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, list_two);

    let key_one = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key one");
    let key_two = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key two");
    drain_rows(&mut engine, &rows);
    engine.unsubscribe(key_one);
    rows.put(watched, b"y");
    engine.note_ops(&[DbOp::Put {
        key: watched,
        parent: yomi_core::ParentWrite::Keep,
        rank: yomi_core::RankWrite::Keep,
        bytes: b"y".to_vec(),
    }]);
    let deltas = drain_rows(&mut engine, &rows);
    assert!(deltas.iter().any(|delta| delta.query_id == key_two));
    assert!(deltas.iter().any(|delta| delta.query_id == list_two));

    let parent_one = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent),
        })
        .expect("parent one");
    let parent_two = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent),
        })
        .expect("parent two");
    drain_rows(&mut engine, &rows);
    engine.unsubscribe(parent_one);
    rows.put_ranked(watched, Some(parent), 7, b"y");
    note_set(&mut engine, watched, parent, None);
    let deltas = drain_rows(&mut engine, &rows);
    assert!(deltas.iter().any(|delta| delta.query_id == parent_two));
}

#[test]
fn full_capacity_parent_lookup_survives_middle_removes() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let lists: Vec<_> = (0..MAX_QUERIES)
        .map(|i| {
            engine
                .subscribe(QuerySpec::List {
                    kind: ITEM,
                    parent: Some(key(EntityKind(9), i as u64)),
                })
                .expect("parent cap")
        })
        .collect();
    drain_rows(&mut engine, &rows);
    for (i, id) in lists.iter().enumerate() {
        let parent = key(EntityKind(9), i as u64);
        rows.put_ranked(key(ITEM, 1000 + i as u64), Some(parent), 1, b"c");
        note_set(&mut engine, key(ITEM, 1000 + i as u64), parent, None);
        let deltas = drain_rows(&mut engine, &rows);
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].query_id, *id);
    }
    engine.unsubscribe(lists[MAX_QUERIES / 2]);
    note_set(
        &mut engine,
        key(ITEM, 1),
        key(EntityKind(9), (MAX_QUERIES / 2) as u64),
        None,
    );
    assert!(drain_rows(&mut engine, &rows).is_empty());
    let parent0 = key(EntityKind(9), 0);
    rows.put_ranked(key(ITEM, 2), Some(parent0), 2, b"n");
    note_set(&mut engine, key(ITEM, 2), parent0, None);
    assert_eq!(drain_rows(&mut engine, &rows)[0].query_id, lists[0]);
    let parent_last = key(EntityKind(9), (MAX_QUERIES - 1) as u64);
    rows.put_ranked(key(ITEM, 3), Some(parent_last), 3, b"n");
    note_set(&mut engine, key(ITEM, 3), parent_last, None);
    assert_eq!(
        drain_rows(&mut engine, &rows)[0].query_id,
        lists[MAX_QUERIES - 1]
    );
}

#[test]
fn unsubscribed_parent_list_does_not_leak_into_a_reused_bit() {
    let mut engine = QueryEngine::new();
    let rows = MemRows::new();
    let parent = key(EntityKind(9), 1);
    let list = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent),
        })
        .expect("parent list");
    drain_rows(&mut engine, &rows);
    engine.unsubscribe(list);

    let watch = engine
        .subscribe(QuerySpec::Key { key: key(OTHER, 4) })
        .expect("reuse");
    drain_rows(&mut engine, &rows);

    engine.mark_dirty(&[key(ITEM, 10)]);
    assert!(drain_rows(&mut engine, &rows).is_empty());

    let mut rows = MemRows::new();
    rows.put(key(OTHER, 4), b"w");
    engine.mark_dirty(&[key(OTHER, 4)]);
    let deltas = drain_rows(&mut engine, &rows);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].query_id, watch);
}
