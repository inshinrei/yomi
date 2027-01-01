use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};

use yomi_core::ParentWrite;

use crate::{AppliedOp, MAX_QUERIES, QueryEngine, QuerySpec};

const ITEM: EntityKind = EntityKind(1);
const OTHER: EntityKind = EntityKind(2);

struct Rows;

impl crate::QueryRows for Rows {
    fn entity_bytes(&self, _key: EntityKey) -> Result<Option<Vec<u8>>, yomi_storage::StorageError> {
        Ok(None)
    }
}

fn key(kind: EntityKind, id: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: id,
    }
}

fn drain(engine: &mut QueryEngine) -> Vec<crate::QueryNote> {
    let ws = yomi_core::WorkingSet::new();
    let mut notes = Vec::new();
    engine.drain_notes(&ws, &Rows, &mut notes).expect("drain");
    notes
}

fn note_set(
    engine: &mut QueryEngine,
    child: EntityKey,
    parent: EntityKey,
    previous: Option<EntityKey>,
) {
    engine.note_applied(&[AppliedOp {
        key: child,
        write: ParentWrite::Set(parent),
        previous,
    }]);
}

#[test]
fn parent_scoped_list_ignores_the_same_kind_under_another_parent() {
    let mut engine = QueryEngine::new();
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
    drain(&mut engine);

    note_set(&mut engine, key(ITEM, 10), parent_b, None);
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, list_b);

    note_set(&mut engine, key(ITEM, 11), parent_a, None);
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, list_a);
}

#[test]
fn kind_wide_list_sees_writes_under_both_parents() {
    let mut engine = QueryEngine::new();
    let parent_a = key(EntityKind(9), 1);
    let parent_b = key(EntityKind(9), 2);
    let wide = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .expect("wide");
    drain(&mut engine);

    note_set(&mut engine, key(ITEM, 10), parent_a, None);
    assert_eq!(drain(&mut engine)[0].id, wide);
    note_set(&mut engine, key(ITEM, 11), parent_b, None);
    assert_eq!(drain(&mut engine)[0].id, wide);
}

#[test]
fn move_between_parents_dirties_old_and_new_lists() {
    let mut engine = QueryEngine::new();
    let parent_a = key(EntityKind(9), 1);
    let parent_b = key(EntityKind(9), 2);
    let child = key(ITEM, 10);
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
    drain(&mut engine);

    note_set(&mut engine, child, parent_b, Some(parent_a));
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().any(|note| note.id == list_a));
    assert!(notes.iter().any(|note| note.id == list_b));
}

#[test]
fn parent_scoped_list_sees_delete_of_its_child() {
    let mut engine = QueryEngine::new();
    let parent_a = key(EntityKind(9), 1);
    let child = key(ITEM, 10);
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .expect("a");
    drain(&mut engine);

    engine.note_applied(&[AppliedOp {
        key: child,
        write: ParentWrite::Keep,
        previous: Some(parent_a),
    }]);
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, list_a);
}

#[test]
fn mark_dirty_dirties_every_parent_list_of_that_kind() {
    let mut engine = QueryEngine::new();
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
    drain(&mut engine);

    engine.mark_dirty(&[key(ITEM, 10)]);
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().any(|note| note.id == list_a));
    assert!(notes.iter().any(|note| note.id == list_b));
}

#[test]
fn delete_with_unknown_parent_dirties_parent_scoped_lists() {
    let mut engine = QueryEngine::new();
    let parent_a = key(EntityKind(9), 1);
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent_a),
        })
        .expect("a");
    drain(&mut engine);

    engine.note_ops(&[DbOp::Delete { key: key(ITEM, 10) }]);
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, list_a);
}

#[test]
fn unknown_parent_on_an_unrelated_kind_marks_zero_bits() {
    let mut engine = QueryEngine::new();
    engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(key(EntityKind(9), 1)),
        })
        .expect("a");
    drain(&mut engine);

    engine.mark_dirty(&[key(OTHER, 1)]);
    assert!(drain(&mut engine).is_empty());
    engine.note_ops(&[DbOp::Delete { key: key(OTHER, 2) }]);
    assert!(drain(&mut engine).is_empty());
}

#[test]
fn shared_interest_keeps_the_remaining_subscriber() {
    let mut engine = QueryEngine::new();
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
    drain(&mut engine);
    engine.unsubscribe(list_one);
    engine.note_ops(&[DbOp::Put {
        key: watched,
        parent: yomi_core::ParentWrite::Keep,
        bytes: b"x".to_vec(),
    }]);
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, list_two);

    let key_one = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key one");
    let key_two = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key two");
    drain(&mut engine);
    engine.unsubscribe(key_one);
    engine.note_ops(&[DbOp::Put {
        key: watched,
        parent: yomi_core::ParentWrite::Keep,
        bytes: b"y".to_vec(),
    }]);
    let notes = drain(&mut engine);
    assert!(notes.iter().any(|note| note.id == key_two));
    assert!(notes.iter().any(|note| note.id == list_two));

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
    drain(&mut engine);
    engine.unsubscribe(parent_one);
    note_set(&mut engine, watched, parent, None);
    let notes = drain(&mut engine);
    assert!(notes.iter().any(|note| note.id == parent_two));
}

#[test]
fn full_capacity_parent_lookup_survives_middle_removes() {
    let mut engine = QueryEngine::new();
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
    drain(&mut engine);
    for (i, id) in lists.iter().enumerate() {
        note_set(
            &mut engine,
            key(ITEM, 1000 + i as u64),
            key(EntityKind(9), i as u64),
            None,
        );
        let notes = drain(&mut engine);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, *id);
    }
    engine.unsubscribe(lists[MAX_QUERIES / 2]);
    note_set(
        &mut engine,
        key(ITEM, 1),
        key(EntityKind(9), (MAX_QUERIES / 2) as u64),
        None,
    );
    assert!(drain(&mut engine).is_empty());
    note_set(&mut engine, key(ITEM, 2), key(EntityKind(9), 0), None);
    assert_eq!(drain(&mut engine)[0].id, lists[0]);
    note_set(
        &mut engine,
        key(ITEM, 3),
        key(EntityKind(9), (MAX_QUERIES - 1) as u64),
        None,
    );
    assert_eq!(drain(&mut engine)[0].id, lists[MAX_QUERIES - 1]);
}

#[test]
fn unsubscribed_parent_list_does_not_leak_into_a_reused_bit() {
    let mut engine = QueryEngine::new();
    let parent = key(EntityKind(9), 1);
    let list = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: Some(parent),
        })
        .expect("parent list");
    drain(&mut engine);
    engine.unsubscribe(list);

    let watch = engine
        .subscribe(QuerySpec::Key { key: key(OTHER, 4) })
        .expect("reuse");
    drain(&mut engine);

    engine.mark_dirty(&[key(ITEM, 10)]);
    assert!(drain(&mut engine).is_empty());

    engine.mark_dirty(&[key(OTHER, 4)]);
    let notes = drain(&mut engine);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, watch);
}
