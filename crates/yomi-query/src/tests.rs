use yomi_core::{CachedRow, WorkingSet};
use yomi_id::{EntityKey, EntityKind};
use yomi_storage::StorageError;

use crate::{DirtyKey, MAX_QUERIES, QueryEngine, QueryError, QueryNote, QueryRows, QuerySpec};

const ITEM: EntityKind = EntityKind(1);
const OTHER: EntityKind = EntityKind(2);
const LIST: EntityKind = EntityKind(3);
const KV: EntityKind = EntityKind(4);
const COUNTER: EntityKind = EntityKind(5);

struct MemRows {
    rows: Vec<(EntityKey, Vec<u8>)>,
}

impl MemRows {
    fn new() -> Self {
        Self { rows: Vec::new() }
    }

    fn put(&mut self, key: EntityKey, bytes: &[u8]) {
        if let Some(slot) = self.rows.iter_mut().find(|(held, _)| *held == key) {
            slot.1 = bytes.to_vec();
            return;
        }
        self.rows.push((key, bytes.to_vec()));
    }
}

impl QueryRows for MemRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self
            .rows
            .iter()
            .find(|(held, _)| *held == key)
            .map(|(_, bytes)| bytes.clone()))
    }
}

fn key(kind: EntityKind, id: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: id,
    }
}

fn dirty(key: EntityKey) -> DirtyKey {
    DirtyKey { key, parent: None }
}

fn dirty_child(key: EntityKey, parent: EntityKey) -> DirtyKey {
    DirtyKey {
        key,
        parent: Some(parent),
    }
}

fn put_ws(ws: &mut WorkingSet, key: EntityKey, bytes: &[u8]) {
    ws.upsert(key, CachedRow::from_slice(bytes));
}

fn drain(engine: &mut QueryEngine, ws: &WorkingSet, rows: &MemRows) -> Vec<QueryNote> {
    engine.drain_notes(ws, rows).expect("drain")
}

fn only(notes: &[QueryNote]) -> &QueryNote {
    assert_eq!(notes.len(), 1);
    &notes[0]
}

#[test]
fn subscribe_mutate_unsubscribe_frees_slots_for_each_kind() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let item = key(ITEM, 1);
    let counter = key(COUNTER, 1);
    let kv = key(KV, 1);
    let list_row = key(LIST, 9);
    put_ws(&mut ws, item, b"item");
    put_ws(&mut ws, counter, b"3");
    put_ws(&mut ws, kv, b"dark");
    put_ws(&mut ws, list_row, b"row");

    let ids = [
        engine.subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        }),
        engine.subscribe(QuerySpec::Item { key: item }),
        engine.subscribe(QuerySpec::Counter { key: counter }),
        engine.subscribe(QuerySpec::Kv { key: kv }),
    ];
    let ids: Vec<_> = ids.into_iter().map(|id| id.expect("subscribe")).collect();
    assert_eq!(engine.len(), 4);

    let first = drain(&mut engine, &ws, &rows);
    assert_eq!(first.len(), 3);
    assert!(first.iter().all(|note| note.spec.keyed_key().is_some()));

    put_ws(&mut ws, item, b"item-2");
    put_ws(&mut ws, counter, b"4");
    put_ws(&mut ws, kv, b"light");
    put_ws(&mut ws, list_row, b"row-2");
    engine.note_writes(&[dirty(item), dirty(counter), dirty(kv), dirty(list_row)]);
    let changed = drain(&mut engine, &ws, &rows);
    assert_eq!(changed.len(), 4);
    assert_eq!(
        changed
            .iter()
            .find(|note| note.spec == QuerySpec::Item { key: item })
            .map(|note| note.bytes.as_deref()),
        Some(Some(b"item-2".as_slice()))
    );

    for id in &ids {
        engine.unsubscribe(*id);
        assert!(!engine.contains(*id));
    }
    assert!(engine.is_empty());
    assert_eq!(engine.len(), 0);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
}

#[test]
fn freed_slots_are_reused_without_aliasing_stale_ids() {
    let mut engine = QueryEngine::new();
    let spec = QuerySpec::Item { key: key(ITEM, 1) };
    let stale = engine.subscribe(spec).expect("first");
    engine.unsubscribe(stale);
    assert!(engine.is_empty());

    let live = engine.subscribe(spec).expect("reuse");
    assert_ne!(stale, live);
    assert!(!engine.contains(stale));
    assert!(engine.contains(live));
    engine.unsubscribe(stale);
    assert!(engine.contains(live));
    assert_eq!(engine.len(), 1);
    engine.unsubscribe(live);
    assert!(engine.is_empty());
}

#[test]
fn late_keyed_subscriber_receives_current_value() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let item = key(ITEM, 7);
    let counter = key(COUNTER, 7);
    let kv = key(KV, 7);
    put_ws(&mut ws, item, b"now");
    put_ws(&mut ws, counter, b"11");
    put_ws(&mut ws, kv, b"en");

    let item_id = engine
        .subscribe(QuerySpec::Item { key: item })
        .expect("item");
    let counter_id = engine
        .subscribe(QuerySpec::Counter { key: counter })
        .expect("counter");
    let kv_id = engine.subscribe(QuerySpec::Kv { key: kv }).expect("kv");

    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 3);
    assert_eq!(
        notes
            .iter()
            .find(|note| note.id == item_id)
            .and_then(|note| note.bytes.as_deref()),
        Some(b"now".as_slice())
    );
    assert_eq!(
        notes
            .iter()
            .find(|note| note.id == counter_id)
            .and_then(|note| note.bytes.as_deref()),
        Some(b"11".as_slice())
    );
    assert_eq!(
        notes
            .iter()
            .find(|note| note.id == kv_id)
            .and_then(|note| note.bytes.as_deref()),
        Some(b"en".as_slice())
    );
}

#[test]
fn late_replay_reads_the_value_after_a_mutation() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let item = key(ITEM, 2);
    put_ws(&mut ws, item, b"old");
    let id = engine
        .subscribe(QuerySpec::Item { key: item })
        .expect("subscribe");
    put_ws(&mut ws, item, b"new");
    engine.note_writes(&[dirty(item)]);
    let notes = drain(&mut engine, &ws, &rows);
    let note = only(&notes);
    assert_eq!(note.id, id);
    assert_eq!(note.bytes.as_deref(), Some(b"new".as_slice()));
}

#[test]
fn keyed_queries_ignore_unrelated_keys_and_kinds() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let watched = key(ITEM, 1);
    let other_id = key(ITEM, 2);
    let other_kind = key(OTHER, 1);
    put_ws(&mut ws, watched, b"a");
    let id = engine
        .subscribe(QuerySpec::Item { key: watched })
        .expect("subscribe");
    drain(&mut engine, &ws, &rows);

    put_ws(&mut ws, other_id, b"b");
    put_ws(&mut ws, other_kind, b"c");
    engine.note_writes(&[dirty(other_id), dirty(other_kind)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
    assert!(engine.contains(id));
}

#[test]
fn list_queries_notify_by_kind_and_parent() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    let chat_a = key(ITEM, 10);
    let chat_b = key(ITEM, 11);
    let msg_a = key(LIST, 1);
    let msg_b = key(LIST, 2);
    let other = key(OTHER, 1);

    let all = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("all");
    let scoped = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: Some(chat_a),
        })
        .expect("scoped");

    engine.note_writes(&[dirty_child(msg_a, chat_a)]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().any(|note| note.id == all));
    assert!(notes.iter().any(|note| note.id == scoped));

    engine.note_writes(&[dirty_child(msg_b, chat_b), dirty(other)]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, all);
}

#[test]
fn stale_handle_unsubscribe_is_a_noop() {
    let mut engine = QueryEngine::new();
    let live = engine
        .subscribe(QuerySpec::Kv { key: key(KV, 1) })
        .expect("live");
    engine.unsubscribe(live);
    engine.unsubscribe(live);
    let next = engine
        .subscribe(QuerySpec::Kv { key: key(KV, 1) })
        .expect("next");
    engine.unsubscribe(live);
    assert!(engine.contains(next));
    assert_eq!(engine.len(), 1);
}

#[test]
fn subscribe_at_cap_returns_full() {
    let mut engine = QueryEngine::new();
    let mut ids = Vec::new();
    for i in 0..MAX_QUERIES {
        ids.push(
            engine
                .subscribe(QuerySpec::Item {
                    key: key(ITEM, i as u64),
                })
                .expect("under cap"),
        );
    }
    assert_eq!(
        engine.subscribe(QuerySpec::Item {
            key: key(ITEM, 999)
        }),
        Err(QueryError::Full)
    );
    engine.unsubscribe(ids[0]);
    let reused = engine
        .subscribe(QuerySpec::Item {
            key: key(ITEM, 999),
        })
        .expect("after free");
    assert_ne!(reused, ids[0]);
    assert_eq!(engine.len(), MAX_QUERIES);
}

#[test]
fn absent_key_replay_is_explicit_none() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    let missing = key(ITEM, 404);
    engine
        .subscribe(QuerySpec::Item { key: missing })
        .expect("subscribe");
    engine
        .subscribe(QuerySpec::Counter { key: missing })
        .expect("counter");
    engine
        .subscribe(QuerySpec::Kv { key: missing })
        .expect("kv");
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(notes.len(), 3);
    assert!(notes.iter().all(|note| note.bytes.is_none()));
}

#[test]
fn kv_watch_sees_updates_for_its_key_only() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let theme = key(KV, 1);
    let locale = key(KV, 2);
    put_ws(&mut ws, theme, b"dark");
    put_ws(&mut ws, locale, b"en");
    let id = engine.subscribe(QuerySpec::Kv { key: theme }).expect("kv");
    drain(&mut engine, &ws, &rows);

    put_ws(&mut ws, locale, b"fr");
    engine.note_writes(&[dirty(locale)]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    put_ws(&mut ws, theme, b"light");
    engine.note_writes(&[dirty(theme)]);
    let notes = drain(&mut engine, &ws, &rows);
    let note = only(&notes);
    assert_eq!(note.id, id);
    assert_eq!(note.bytes.as_deref(), Some(b"light".as_slice()));
}

#[test]
fn storage_fallback_and_working_set_precedence() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let mut rows = MemRows::new();
    let stored = key(KV, 8);
    rows.put(stored, b"disk");
    engine.subscribe(QuerySpec::Kv { key: stored }).expect("kv");
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(only(&notes).bytes.as_deref(), Some(b"disk".as_slice()));

    put_ws(&mut ws, stored, b"hot");
    rows.put(stored, b"stale-disk");
    engine.note_writes(&[dirty(stored)]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(only(&notes).bytes.as_deref(), Some(b"hot".as_slice()));
}

#[test]
fn second_drain_without_writes_is_empty() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let item = key(ITEM, 1);
    put_ws(&mut ws, item, b"v");
    engine
        .subscribe(QuerySpec::Item { key: item })
        .expect("subscribe");
    assert_eq!(drain(&mut engine, &ws, &rows).len(), 1);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
}
