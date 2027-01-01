use yomi_core::{CachedRow, DbOp, WorkingSet};
use yomi_id::{EntityKey, EntityKind};
use yomi_storage::StorageError;

use crate::{MAX_QUERIES, QueryEngine, QueryNote, QueryRows, QuerySpec};

const ITEM: EntityKind = EntityKind(1);
const OTHER: EntityKind = EntityKind(2);
const LIST: EntityKind = EntityKind(3);

struct MemRows {
    fail: Option<EntityKey>,
}

impl QueryRows for MemRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        if self.fail == Some(key) {
            return Err(StorageError::Io);
        }
        Ok(None)
    }
}

fn key(kind: EntityKind, id: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: id,
    }
}

fn drain(engine: &mut QueryEngine, ws: &WorkingSet, rows: &MemRows) -> Vec<QueryNote> {
    let mut notes = Vec::new();
    engine.drain_notes(ws, rows, &mut notes).expect("drain");
    notes
}

fn ids(notes: &[QueryNote]) -> Vec<crate::QueryId> {
    notes.iter().map(|note| note.id).collect()
}

#[test]
fn unrelated_kind_marks_zero_bits_and_emits_zero_notes() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows { fail: None };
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
    engine.note_ops(&[DbOp::Delete {
        key: key(OTHER, 2),
        parent: None,
    }]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
}

#[test]
fn burst_of_500_events_emits_one_note_per_affected_query() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows { fail: None };
    let watched = key(ITEM, 1);
    ws.upsert(watched, CachedRow::from_slice(b"v"));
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
            ops.push(DbOp::Put {
                key: key(LIST, i as u64),
                parent: None,
                previous_parent: None,
                bytes: b"row".to_vec(),
            });
        } else {
            ops.push(DbOp::Put {
                key: watched,
                parent: None,
                previous_parent: None,
                bytes: b"v".to_vec(),
            });
        }
    }
    engine.note_ops(&ops);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 2);
    let got = ids(&notes);
    assert!(got.contains(&list));
    assert!(got.contains(&keyed));
    assert!(!got.contains(&idle));
    assert!(drain(&mut engine, &ws, &rows).is_empty());
}

#[test]
fn reused_bit_does_not_inherit_stale_dirty_or_interest() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows { fail: None };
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
    assert_eq!(first[0].id, live);

    engine.mark_dirty(&[key(ITEM, 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    engine.mark_dirty(&[key(OTHER, 4)]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, live);
}

#[test]
fn keyed_query_is_notified_only_for_its_key() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows { fail: None };
    let watched = key(ITEM, 1);
    ws.upsert(watched, CachedRow::from_slice(b"a"));
    let id = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key");
    drain(&mut engine, &ws, &rows);

    engine.mark_dirty(&[key(ITEM, 2), key(OTHER, 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    engine.mark_dirty(&[watched]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, id);
}

#[test]
fn list_query_is_notified_by_kind() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows { fail: None };
    let list = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &ws, &rows);

    engine.mark_dirty(&[key(OTHER, 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    engine.mark_dirty(&[key(LIST, 8)]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, list);
}

#[test]
fn indexes_are_empty_after_every_query_unsubscribes() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows { fail: None };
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
    let rows = MemRows { fail: None };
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
    let id = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("live");
    drain(&mut engine, &ws, &rows);
    engine.mark_dirty(&[watched]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, id);
    assert_eq!(notes[0].bytes.as_deref(), Some(b"live".as_slice()));
}

#[test]
fn drain_error_keeps_dirty_queries_pending() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let mut rows = MemRows { fail: None };
    let first = key(ITEM, 1);
    let second = key(ITEM, 2);
    let id_a = engine.subscribe(QuerySpec::Key { key: first }).expect("a");
    let id_b = engine.subscribe(QuerySpec::Key { key: second }).expect("b");
    drain(&mut engine, &ws, &rows);
    engine.mark_dirty(&[first, second]);
    rows.fail = Some(second);
    let mut notes = Vec::new();
    assert_eq!(
        engine.drain_notes(&ws, &rows, &mut notes),
        Err(StorageError::Io)
    );
    assert!(notes.is_empty());

    rows.fail = None;
    engine.drain_notes(&ws, &rows, &mut notes).expect("retry");
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().any(|note| note.id == id_a));
    assert!(notes.iter().any(|note| note.id == id_b));
}

#[test]
fn full_capacity_kind_and_key_lookup_survives_middle_removes() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows { fail: None };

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
        engine.mark_dirty(&[key(EntityKind(i as u16), 1)]);
        let notes = drain(&mut engine, &ws, &rows);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, *id);
    }
    engine.unsubscribe(lists[MAX_QUERIES / 2]);
    engine.mark_dirty(&[key(EntityKind((MAX_QUERIES / 2) as u16), 1)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
    engine.mark_dirty(&[key(EntityKind(0), 1)]);
    assert_eq!(drain(&mut engine, &ws, &rows)[0].id, lists[0]);
    engine.mark_dirty(&[key(EntityKind((MAX_QUERIES - 1) as u16), 1)]);
    assert_eq!(drain(&mut engine, &ws, &rows)[0].id, lists[MAX_QUERIES - 1]);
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
        engine.mark_dirty(&[key(ITEM, i as u64)]);
        let notes = drain(&mut engine, &ws, &rows);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, *id);
    }
    engine.unsubscribe(keyed[MAX_QUERIES / 2]);
    engine.mark_dirty(&[key(ITEM, (MAX_QUERIES / 2) as u64)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
    engine.mark_dirty(&[key(ITEM, 0)]);
    assert_eq!(drain(&mut engine, &ws, &rows)[0].id, keyed[0]);
    engine.mark_dirty(&[key(ITEM, (MAX_QUERIES - 1) as u64)]);
    assert_eq!(drain(&mut engine, &ws, &rows)[0].id, keyed[MAX_QUERIES - 1]);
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
