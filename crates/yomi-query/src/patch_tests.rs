use yomi_core::{DbOp, ParentWrite, RankWrite};
use yomi_id::EntityKind;

use crate::test_rows::{MemRows, drain, key};
use crate::{AppliedOp, MEMBERSHIP_CAP, QueryEngine, QuerySpec};
use yomi_storage::StorageError;

const LIST: EntityKind = EntityKind(3);

fn put_keep(key: yomi_id::EntityKey, bytes: &[u8]) -> DbOp {
    DbOp::Put {
        key,
        parent: ParentWrite::Keep,
        rank: RankWrite::Keep,
        bytes: bytes.to_vec(),
    }
}

fn payload(delta: &crate::Delta) -> Vec<(u64, Vec<u8>)> {
    delta
        .upserted
        .iter()
        .map(|row| (row.local, row.value.clone()))
        .collect()
}

#[test]
fn keep_keep_patch_matches_full_scan_delta() {
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    rows.put(key(LIST, 2), b"b");

    let mut scan = QueryEngine::new();
    let mut patch = QueryEngine::new();
    let spec = QuerySpec::List {
        kind: LIST,
        parent: None,
    };
    scan.subscribe(spec).expect("scan");
    patch.subscribe(spec).expect("patch");
    drain(&mut scan, &rows);
    drain(&mut patch, &rows);

    rows.put(key(LIST, 2), b"b2");
    scan.mark_dirty(&[key(LIST, 2)]);
    patch.note_ops(&[put_keep(key(LIST, 2), b"b2")]);
    let scanned = drain(&mut scan, &rows);
    let patched = drain(&mut patch, &rows);
    assert_eq!(scanned.len(), 1);
    assert_eq!(patched.len(), 1);
    assert_eq!(payload(&scanned[0]), payload(&patched[0]));
    assert_eq!(scanned[0].removed, patched[0].removed);
    assert_eq!(scanned[0].order, patched[0].order);
    assert!(patched[0].order.is_none());
}

#[test]
fn rank_change_still_rescans_and_emits_order() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put_ranked(key(LIST, 1), None, 1, b"a");
    rows.put_ranked(key(LIST, 2), None, 2, b"b");
    engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &rows);

    rows.put_ranked(key(LIST, 1), None, 9, b"a");
    engine.note_ops(&[DbOp::Put {
        key: key(LIST, 1),
        parent: ParentWrite::Keep,
        rank: RankWrite::Set(9),
        bytes: b"a".to_vec(),
    }]);
    let delta = drain(&mut engine, &rows);
    assert_eq!(delta.len(), 1);
    assert_eq!(delta[0].order.as_deref(), Some([2, 1].as_slice()));
}

#[test]
fn note_applied_keep_keep_patches_the_painted_row() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &rows);
    rows.put(key(LIST, 1), b"z");
    engine.note_applied(&[AppliedOp {
        key: key(LIST, 1),
        write: ParentWrite::Keep,
        rank: RankWrite::Keep,
        previous: None,
        delete: false,
    }]);
    let delta = drain(&mut engine, &rows);
    assert_eq!(delta.len(), 1);
    assert_eq!(delta[0].upserted[0].value.as_slice(), b"z");
    assert!(delta[0].order.is_none());
}

fn keep_applied(local: u64) -> AppliedOp {
    AppliedOp {
        key: key(LIST, local),
        write: ParentWrite::Keep,
        rank: RankWrite::Keep,
        previous: None,
        delete: false,
    }
}

#[test]
fn keep_keep_insert_scans_and_paints_the_new_row() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 2), b"b");
    engine.note_ops(&[put_keep(key(LIST, 2), b"b")]);
    let delta = drain(&mut engine, &rows);
    assert_eq!(delta.len(), 1);
    assert!(delta[0].upserted.iter().any(|row| row.local == 2));
    assert!(delta[0].removed.is_empty());
}

#[test]
fn keep_keep_edit_outside_the_painted_prefix_emits_nothing() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    for local in 1..=(MEMBERSHIP_CAP as u64 + 1) {
        rows.put(key(LIST, local), b"r");
    }
    let id = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &rows);
    let before = engine.painted_ids(id).expect("painted").to_vec();

    rows.put(key(LIST, MEMBERSHIP_CAP as u64 + 1), b"z");
    engine.note_ops(&[put_keep(key(LIST, MEMBERSHIP_CAP as u64 + 1), b"z")]);
    assert!(drain(&mut engine, &rows).is_empty());
    assert_eq!(engine.painted_ids(id), Some(before.as_slice()));
}

#[test]
fn mixed_patch_and_delete_takes_the_full_scan() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    rows.put(key(LIST, 2), b"b");
    engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 1), b"a2");
    rows.delete(key(LIST, 2));
    engine.note_ops(&[
        put_keep(key(LIST, 1), b"a2"),
        DbOp::Delete { key: key(LIST, 2) },
    ]);
    let delta = drain(&mut engine, &rows);
    assert_eq!(delta.len(), 1);
    assert_eq!(delta[0].removed.as_slice(), &[2]);
    assert!(delta[0].upserted.iter().any(|row| row.local == 1));
}

#[test]
fn mark_dirty_after_note_applied_forces_a_scan() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put_ranked(key(LIST, 1), None, 1, b"a");
    rows.put_ranked(key(LIST, 2), None, 2, b"b");
    engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &rows);

    rows.put_ranked(key(LIST, 1), None, 9, b"a");
    engine.note_applied(&[keep_applied(1)]);
    engine.mark_dirty(&[key(LIST, 1)]);
    let delta = drain(&mut engine, &rows);
    assert_eq!(delta.len(), 1);
    assert_eq!(delta[0].order.as_deref(), Some([2, 1].as_slice()));
}

#[test]
fn keyed_and_list_emit_the_same_edited_bytes() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    let list = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    let keyed = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 1) })
        .expect("key");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 1), b"z");
    engine.note_applied(&[keep_applied(1)]);
    let deltas = drain(&mut engine, &rows);
    assert_eq!(deltas.len(), 2);
    for id in [list, keyed] {
        let delta = deltas
            .iter()
            .find(|delta| delta.query_id == id)
            .expect("delta");
        assert_eq!(delta.upserted.len(), 1);
        assert_eq!(delta.upserted[0].value.as_slice(), b"z");
    }
}

#[test]
fn patch_stamp_overflow_scans_and_does_not_duplicate_upserts() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    for local in 1..=80 {
        rows.put(key(LIST, local), b"r");
    }
    for _ in 0..32 {
        engine
            .subscribe(QuerySpec::List {
                kind: LIST,
                parent: None,
            })
            .expect("list");
    }
    drain(&mut engine, &rows);

    let mut ops = Vec::new();
    for local in 1..=80 {
        rows.put(key(LIST, local), b"s");
        ops.push(keep_applied(local));
    }
    engine.note_applied(&ops);
    let first = drain(&mut engine, &rows);
    assert_eq!(first.len(), 32);

    engine.note_applied(&ops);
    assert!(drain(&mut engine, &rows).is_empty());
}

#[test]
fn patch_drain_error_leaves_versions_stamps_and_pending_unchanged() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    rows.put(key(LIST, 2), b"b");
    let id = engine
        .subscribe(QuerySpec::List {
            kind: LIST,
            parent: None,
        })
        .expect("list");
    drain(&mut engine, &rows);
    let version = engine.version_of(id);

    rows.put(key(LIST, 1), b"a2");
    rows.put(key(LIST, 2), b"b2");
    engine.note_applied(&[keep_applied(1), keep_applied(2)]);
    rows.fail_key(key(LIST, 2));
    let mut deltas = Vec::new();
    assert_eq!(
        engine.drain_deltas(&rows, &mut deltas),
        Err(StorageError::Io)
    );
    assert!(deltas.is_empty());
    assert_eq!(engine.version_of(id), version);
    assert_eq!(engine.painted_ids(id), Some([1, 2].as_slice()));

    rows.clear_fail();
    engine.drain_deltas(&rows, &mut deltas).expect("retry");
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].upserted.len(), 2);
}
