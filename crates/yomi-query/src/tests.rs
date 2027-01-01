use yomi_core::{
    CachedRow, CommandBytes, CoreEngine, CoreError, DbOp, DomainReducer, Effect, Event, StepCtx,
    WorkingSet,
};
use yomi_id::{EntityKey, EntityKind};
use yomi_storage::StorageError;

use crate::{MAX_QUERIES, QueryEngine, QueryError, QueryNote, QueryRows, QuerySpec};

const ITEM: EntityKind = EntityKind(1);
const OTHER: EntityKind = EntityKind(2);
const LIST: EntityKind = EntityKind(3);

struct MemRows {
    rows: Vec<(EntityKey, Vec<u8>)>,
    fail: Option<EntityKey>,
}

impl MemRows {
    fn new() -> Self {
        Self {
            rows: Vec::new(),
            fail: None,
        }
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
        if self.fail == Some(key) {
            return Err(StorageError::Io);
        }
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

fn put_op(key: EntityKey, bytes: &[u8]) -> DbOp {
    DbOp::Put {
        key,
        parent: None,
        previous_parent: None,
        bytes: bytes.to_vec(),
    }
}

fn put_ws(ws: &mut WorkingSet, key: EntityKey, bytes: &[u8]) {
    ws.upsert(key, CachedRow::from_slice(bytes));
}

fn drain(engine: &mut QueryEngine, ws: &WorkingSet, rows: &MemRows) -> Vec<QueryNote> {
    let mut notes = Vec::new();
    engine.drain_notes(ws, rows, &mut notes).expect("drain");
    notes
}

fn only(notes: &[QueryNote]) -> &QueryNote {
    assert_eq!(notes.len(), 1);
    &notes[0]
}

fn fill_cap(engine: &mut QueryEngine) -> Vec<crate::QueryId> {
    let mut ids = Vec::new();
    for i in 0..MAX_QUERIES {
        ids.push(
            engine
                .subscribe(QuerySpec::Key {
                    key: key(ITEM, i as u64),
                })
                .expect("under cap"),
        );
    }
    ids
}

#[test]
fn subscribe_mutate_unsubscribe_frees_slots_for_list_and_key() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let watched = key(ITEM, 1);
    let list_row = key(LIST, 9);
    put_ws(&mut ws, watched, b"item");
    put_ws(&mut ws, list_row, b"row");

    let list = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    let keyed = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key");

    let first = drain(&mut engine, &ws, &rows);
    assert_eq!(first.len(), 2);
    assert_eq!(
        first
            .iter()
            .find(|note| note.id == keyed)
            .and_then(|note| note.bytes.as_deref()),
        Some(b"item".as_slice())
    );
    assert_eq!(
        first
            .iter()
            .find(|note| note.id == list)
            .map(|note| note.bytes.as_deref()),
        Some(None)
    );

    put_ws(&mut ws, watched, b"item-2");
    put_ws(&mut ws, list_row, b"row-2");
    engine.note_ops(&[put_op(watched, b"item-2"), put_op(list_row, b"row-2")]);
    let changed = drain(&mut engine, &ws, &rows);
    assert_eq!(changed.len(), 2);
    assert_eq!(
        changed
            .iter()
            .find(|note| note.id == keyed)
            .and_then(|note| note.bytes.as_deref()),
        Some(b"item-2".as_slice())
    );

    engine.unsubscribe(list);
    engine.unsubscribe(keyed);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
    let ids = fill_cap(&mut engine);
    assert_eq!(ids.len(), MAX_QUERIES);
}

#[test]
fn freed_slots_are_reused_without_aliasing_stale_ids() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    let spec = QuerySpec::Key { key: key(ITEM, 1) };
    let stale = engine.subscribe(spec).expect("first");
    engine.unsubscribe(stale);
    let live = engine.subscribe(spec).expect("reuse");
    assert_ne!(stale, live);
    engine.unsubscribe(stale);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(only(&notes).id, live);
}

#[test]
fn late_keyed_subscriber_receives_current_value() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let watched = key(ITEM, 7);
    put_ws(&mut ws, watched, b"now");
    let id = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key");
    let notes = drain(&mut engine, &ws, &rows);
    let note = only(&notes);
    assert_eq!(note.id, id);
    assert_eq!(note.bytes.as_deref(), Some(b"now".as_slice()));
}

#[test]
fn late_list_subscriber_is_reported_on_the_first_drain() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    let id = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    let notes = drain(&mut engine, &ws, &rows);
    let note = only(&notes);
    assert_eq!(note.id, id);
    assert_eq!(
        note.spec,
        QuerySpec::List {
            kind: LIST,
            parent: None
        }
    );
    assert!(note.bytes.is_none());
}

#[test]
fn late_replay_reads_the_value_after_a_mutation() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let watched = key(ITEM, 2);
    put_ws(&mut ws, watched, b"old");
    let id = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("subscribe");
    put_ws(&mut ws, watched, b"new");
    engine.note_ops(&[put_op(watched, b"new")]);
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
    engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("subscribe");
    drain(&mut engine, &ws, &rows);

    put_ws(&mut ws, other_id, b"b");
    put_ws(&mut ws, other_kind, b"c");
    engine.note_ops(&[put_op(other_id, b"b"), put_op(other_kind, b"c")]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
}

#[test]
fn list_queries_notify_by_kind() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    let msg = key(LIST, 1);
    let other = key(OTHER, 1);
    let list = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &ws, &rows);

    engine.note_ops(&[put_op(other, b"x")]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    engine.note_ops(&[DbOp::Delete {
        key: msg,
        parent: None,
    }]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(only(&notes).id, list);
}

#[test]
fn stale_handle_unsubscribe_is_a_noop() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    let live = engine
        .subscribe(QuerySpec::Key { key: key(ITEM, 1) })
        .expect("live");
    engine.unsubscribe(live);
    engine.unsubscribe(live);
    let next = engine
        .subscribe(QuerySpec::Key { key: key(ITEM, 1) })
        .expect("next");
    engine.unsubscribe(live);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(only(&notes).id, next);
}

#[test]
fn subscribe_at_cap_returns_full() {
    let mut engine = QueryEngine::new();
    let ids = fill_cap(&mut engine);
    assert_eq!(
        engine.subscribe(QuerySpec::Key {
            key: key(ITEM, 999)
        }),
        Err(QueryError::Full)
    );
    engine.unsubscribe(ids[0]);
    let reused = engine
        .subscribe(QuerySpec::Key {
            key: key(ITEM, 999),
        })
        .expect("after free");
    assert_ne!(reused, ids[0]);
    assert_eq!(
        engine.subscribe(QuerySpec::Key {
            key: key(ITEM, 1000)
        }),
        Err(QueryError::Full)
    );
}

#[test]
fn absent_key_replay_is_explicit_none() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let rows = MemRows::new();
    engine
        .subscribe(QuerySpec::Key {
            key: key(ITEM, 404),
        })
        .expect("subscribe");
    let notes = drain(&mut engine, &ws, &rows);
    assert!(only(&notes).bytes.is_none());
}

#[test]
fn keyed_watch_sees_updates_for_its_key_only() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let theme = key(ITEM, 1);
    let locale = key(ITEM, 2);
    put_ws(&mut ws, theme, b"dark");
    put_ws(&mut ws, locale, b"en");
    let id = engine
        .subscribe(QuerySpec::Key { key: theme })
        .expect("key");
    drain(&mut engine, &ws, &rows);

    put_ws(&mut ws, locale, b"fr");
    engine.note_ops(&[put_op(locale, b"fr")]);
    assert!(drain(&mut engine, &ws, &rows).is_empty());

    put_ws(&mut ws, theme, b"light");
    engine.note_ops(&[put_op(theme, b"light")]);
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
    let stored = key(ITEM, 8);
    rows.put(stored, b"disk");
    engine
        .subscribe(QuerySpec::Key { key: stored })
        .expect("key");
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(only(&notes).bytes.as_deref(), Some(b"disk".as_slice()));

    put_ws(&mut ws, stored, b"hot");
    rows.put(stored, b"stale-disk");
    engine.note_ops(&[put_op(stored, b"hot")]);
    let notes = drain(&mut engine, &ws, &rows);
    assert_eq!(only(&notes).bytes.as_deref(), Some(b"hot".as_slice()));
}

#[test]
fn drain_error_leaves_pending_notes() {
    let mut engine = QueryEngine::new();
    let ws = WorkingSet::new();
    let mut rows = MemRows::new();
    let first = key(ITEM, 1);
    let second = key(ITEM, 2);
    rows.put(first, b"a");
    rows.put(second, b"b");
    let id_a = engine.subscribe(QuerySpec::Key { key: first }).expect("a");
    let id_b = engine.subscribe(QuerySpec::Key { key: second }).expect("b");
    rows.fail = Some(second);
    let mut notes = vec![QueryNote {
        id: id_a,
        spec: QuerySpec::Key { key: first },
        bytes: None,
    }];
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
fn second_drain_without_writes_is_empty() {
    let mut engine = QueryEngine::new();
    let mut ws = WorkingSet::new();
    let rows = MemRows::new();
    let watched = key(ITEM, 1);
    put_ws(&mut ws, watched, b"v");
    engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("subscribe");
    assert_eq!(drain(&mut engine, &ws, &rows).len(), 1);
    assert!(drain(&mut engine, &ws, &rows).is_empty());
}

struct Writer;

impl DomainReducer for Writer {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        let watched = key(ITEM, 1);
        ctx.working_set()
            .upsert(watched, CachedRow::from_slice(cmd));
        ctx.emit(Effect::DbWriteBatch {
            tx_id: 1,
            ops: vec![DbOp::Put {
                key: watched,
                parent: None,
                previous_parent: None,
                bytes: cmd.to_vec(),
            }],
        })?;
        Ok(())
    }

    fn on_inbound_batch(
        &mut self,
        _ctx: &mut StepCtx<'_>,
        _decoded_events: &[u8],
    ) -> Result<(), CoreError> {
        Ok(())
    }
}

#[test]
fn core_step_db_write_batch_notifies_then_drain_reads_working_set() {
    let mut core = CoreEngine::new(Writer);
    let mut engine = QueryEngine::new();
    let rows = MemRows::new();
    let watched = key(ITEM, 1);
    let keyed = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key");
    let list = engine
        .subscribe(QuerySpec::List {
            kind: ITEM,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, core.working_set(), &rows);

    let mut effects = Vec::new();
    core.step(
        Event::UserCommand {
            cmd_id: 1,
            payload: CommandBytes::new(b"from-core".to_vec()),
        },
        0,
        &mut effects,
    )
    .expect("step");

    let mut saw_batch = false;
    for effect in &effects {
        if let Effect::DbWriteBatch { ops, .. } = effect {
            engine.note_ops(ops);
            saw_batch = true;
        }
    }
    assert!(saw_batch);

    let notes = drain(&mut engine, core.working_set(), &rows);
    assert_eq!(notes.len(), 2);
    assert_eq!(
        notes
            .iter()
            .find(|note| note.id == keyed)
            .and_then(|note| note.bytes.as_deref()),
        Some(b"from-core".as_slice())
    );
    assert_eq!(
        notes
            .iter()
            .find(|note| note.id == list)
            .map(|note| note.bytes.as_deref()),
        Some(None)
    );
}
