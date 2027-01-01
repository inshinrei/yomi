use yomi_core::{DbOp, ParentWrite, RankWrite};
use yomi_id::EntityKind;

use crate::test_rows::{MemRows, drain, key};
use crate::{AppliedOp, QueryEngine, QuerySpec};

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

#[test]
fn dirty_percent_clamps_at_the_boundary() {
    let mut engine = QueryEngine::new();
    assert_eq!(engine.requery_dirty_percent(), 100);
    engine.set_requery_dirty_percent(0);
    assert_eq!(engine.requery_dirty_percent(), 1);
    engine.set_requery_dirty_percent(200);
    assert_eq!(engine.requery_dirty_percent(), 100);
    engine.set_requery_dirty_percent(40);
    assert_eq!(engine.requery_dirty_percent(), 40);
}
