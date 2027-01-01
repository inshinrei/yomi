use yomi_core::{DbOp, ParentWrite, RankWrite};
use yomi_id::EntityKind;
use yomi_prim::CancelGen;
use yomi_storage::StorageError;

use crate::test_rows::{MemRows, drain, key, only};
use crate::{AppliedOp, DeltaHeader, MEMBERSHIP_CAP, QueryEngine, QuerySpec};

const LIST: EntityKind = EntityKind(3);
const ITEM: EntityKind = EntityKind(1);

fn list_spec() -> QuerySpec {
    QuerySpec::List {
        kind: LIST,
        parent: None,
    }
}

fn put_keep(key: yomi_id::EntityKey, bytes: &[u8]) -> DbOp {
    DbOp::Put {
        key,
        parent: ParentWrite::Keep,
        rank: RankWrite::Keep,
        bytes: bytes.to_vec(),
    }
}

#[test]
fn in_place_edit_emits_one_upsert_and_no_order() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    rows.put(key(LIST, 2), b"b");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 2), b"b2");
    engine.mark_dirty(&[key(LIST, 2)]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert!(delta.order.is_none());
    assert_eq!(delta.upserted.len(), 1);
    assert_eq!(delta.upserted[0].local, 2);
    assert_eq!(delta.upserted[0].value.as_slice(), b"b2");
    assert!(delta.removed.is_empty());
}

#[test]
fn same_length_edit_is_detected() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"aa");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 1), b"bb");
    engine.mark_dirty(&[key(LIST, 1)]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(delta.upserted.len(), 1);
    assert_eq!(delta.upserted[0].value.as_slice(), b"bb");
    assert!(delta.order.is_none());
}

#[test]
fn reorder_emits_painted_ids() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put_ranked(key(LIST, 1), None, 1, b"a");
    rows.put_ranked(key(LIST, 2), None, 2, b"b");
    rows.put_ranked(key(LIST, 3), None, 3, b"c");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.put_ranked(key(LIST, 1), None, 9, b"a");
    engine.mark_dirty(&[key(LIST, 1)]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(delta.order.as_deref(), Some([2, 3, 1].as_slice()));
    assert_eq!(delta.upserted.len(), 1);
    assert_eq!(delta.upserted[0].local, 1);
    assert!(delta.removed.is_empty());
}

#[test]
fn delete_emits_removed() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    rows.put(key(LIST, 2), b"b");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.delete(key(LIST, 1));
    engine.mark_dirty(&[key(LIST, 1)]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(delta.removed.as_slice(), &[1]);
    assert!(delta.upserted.is_empty());
    assert!(delta.order.is_none());
}

#[test]
fn delete_then_readd_upserts_the_row() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.delete(key(LIST, 1));
    engine.mark_dirty(&[key(LIST, 1)]);
    let deleted = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(deleted.removed.as_slice(), &[1]);

    rows.put(key(LIST, 1), b"again");
    engine.mark_dirty(&[key(LIST, 1)]);
    let added = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(added.upserted.len(), 1);
    assert_eq!(added.upserted[0].local, 1);
    assert_eq!(added.upserted[0].value.as_slice(), b"again");
    assert!(added.removed.is_empty());
}

#[test]
fn keyed_upsert_and_delete_emit_deltas() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let watched = key(ITEM, 5);
    let id = engine
        .subscribe(QuerySpec::Key { key: watched })
        .expect("key");
    drain(&mut engine, &rows);

    rows.put(watched, b"v");
    engine.mark_dirty(&[watched]);
    let upsert = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(upsert.query_id, id);
    assert_eq!(upsert.upserted.len(), 1);
    assert_eq!(upsert.upserted[0].value.as_slice(), b"v");

    rows.delete(watched);
    engine.mark_dirty(&[watched]);
    let deleted = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(deleted.removed.as_slice(), &[5]);
    assert!(deleted.upserted.is_empty());
}

#[test]
fn late_subscriber_gets_the_current_snapshot() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 2), b"b");
    rows.put(key(LIST, 1), b"a");
    rows.put(key(ITEM, 8), b"k");
    let list = engine.subscribe(list_spec()).expect("list");
    let keyed = engine
        .subscribe(QuerySpec::Key { key: key(ITEM, 8) })
        .expect("key");
    let deltas = drain(&mut engine, &rows);
    let list_delta = deltas.iter().find(|delta| delta.query_id == list).unwrap();
    assert_eq!(list_delta.order.as_deref(), Some([1, 2].as_slice()));
    assert_eq!(list_delta.upserted.len(), 2);
    let keyed_delta = deltas.iter().find(|delta| delta.query_id == keyed).unwrap();
    assert_eq!(keyed_delta.upserted[0].value.as_slice(), b"k");
}

#[test]
fn version_is_monotonic_and_does_not_alias_after_bit_reuse() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    let spec = QuerySpec::Key { key: key(ITEM, 1) };
    let first = engine.subscribe(spec).expect("first");
    let snap = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(snap.version, 1);

    rows.put(key(ITEM, 1), b"a");
    engine.mark_dirty(&[key(ITEM, 1)]);
    let second = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(second.version, 2);
    engine.unsubscribe(first);

    let reused = engine.subscribe(spec).expect("reuse");
    assert_ne!(first, reused);
    assert_eq!(first.test_bit(), reused.test_bit());
    let next = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(next.query_id, reused);
    assert!(next.version > second.version);
}

#[test]
fn drain_error_leaves_membership_and_pending_unchanged() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    let id = engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);
    assert_eq!(engine.painted_ids(id), Some([1].as_slice()));

    rows.put(key(LIST, 2), b"b");
    engine.mark_dirty(&[key(LIST, 2)]);
    rows.fail_list(LIST);
    let mut deltas = Vec::new();
    assert_eq!(
        engine.drain_deltas(&rows, &mut deltas),
        Err(StorageError::Io)
    );
    assert!(deltas.is_empty());
    assert_eq!(engine.painted_ids(id), Some([1].as_slice()));

    rows.clear_fail();
    engine.drain_deltas(&rows, &mut deltas).expect("retry");
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].upserted[0].local, 2);
    assert_eq!(engine.painted_ids(id), Some([1, 2].as_slice()));
}

#[test]
fn membership_cap_keeps_the_sorted_prefix() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    for i in 0..(MEMBERSHIP_CAP as u64 + 3) {
        rows.put(key(LIST, i), b"r");
    }
    let id = engine.subscribe(list_spec()).expect("list");
    let snap = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(snap.upserted.len(), MEMBERSHIP_CAP);
    assert_eq!(snap.order.as_ref().map(Vec::len), Some(MEMBERSHIP_CAP));
    assert_eq!(
        engine.painted_ids(id).map(<[u64]>::len),
        Some(MEMBERSHIP_CAP)
    );
    assert_eq!(engine.painted_ids(id).unwrap()[0], 0);
    assert_eq!(
        engine.painted_ids(id).unwrap()[MEMBERSHIP_CAP - 1],
        MEMBERSHIP_CAP as u64 - 1
    );

    rows.delete(key(LIST, 0));
    engine.mark_dirty(&[key(LIST, 0)]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(delta.removed.as_slice(), &[0]);
    assert_eq!(delta.upserted.len(), 1);
    assert_eq!(delta.upserted[0].local, MEMBERSHIP_CAP as u64);

    rows.put_ranked(key(LIST, 1_000), None, 0, b"early");
    engine.mark_dirty(&[key(LIST, 1_000)]);
    let evict = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(evict.upserted[0].local, 1_000);
    assert!(evict.removed.contains(&(MEMBERSHIP_CAP as u64)));
}

#[test]
fn mixed_upsert_remove_reorder_at_cap() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    for i in 0..MEMBERSHIP_CAP as u64 {
        rows.put(key(LIST, i), b"r");
    }
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 3), b"edit");
    rows.delete(key(LIST, 4));
    rows.put_ranked(key(LIST, 5), None, 0, b"r");
    engine.mark_dirty(&[key(LIST, 3), key(LIST, 4), key(LIST, 5)]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert!(delta.upserted.iter().any(|row| row.local == 3));
    assert_eq!(delta.removed.as_slice(), &[4]);
    assert_eq!(delta.order.as_ref().map(|ids| ids[1]), Some(5));
}

#[test]
fn rank_change_via_note_ops_emits_order() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put_ranked(key(LIST, 1), None, 1, b"a");
    rows.put_ranked(key(LIST, 2), None, 2, b"b");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.put_ranked(key(LIST, 1), None, 9, b"a");
    engine.note_ops(&[DbOp::Put {
        key: key(LIST, 1),
        parent: ParentWrite::Keep,
        rank: RankWrite::Set(9),
        bytes: b"a".to_vec(),
    }]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(delta.order.as_deref(), Some([2, 1].as_slice()));
}

#[test]
fn insert_via_note_ops_paints_the_new_row() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 2), b"b");
    engine.note_ops(&[put_keep(key(LIST, 2), b"b")]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert!(delta.upserted.iter().any(|row| row.local == 2));
    assert!(delta.removed.is_empty());
}

#[test]
fn edit_outside_the_painted_prefix_emits_nothing() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    for local in 1..=(MEMBERSHIP_CAP as u64 + 1) {
        rows.put(key(LIST, local), b"r");
    }
    let id = engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);
    let before = engine.painted_ids(id).expect("painted").to_vec();

    rows.put(key(LIST, MEMBERSHIP_CAP as u64 + 1), b"z");
    engine.note_ops(&[put_keep(key(LIST, MEMBERSHIP_CAP as u64 + 1), b"z")]);
    assert!(drain(&mut engine, &rows).is_empty());
    assert_eq!(engine.painted_ids(id), Some(before.as_slice()));
}

#[test]
fn mixed_edit_and_delete_via_note_ops_scans() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    rows.put(key(LIST, 2), b"b");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 1), b"a2");
    rows.delete(key(LIST, 2));
    engine.note_ops(&[
        put_keep(key(LIST, 1), b"a2"),
        DbOp::Delete { key: key(LIST, 2) },
    ]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(delta.removed.as_slice(), &[2]);
    assert!(delta.upserted.iter().any(|row| row.local == 1));
}

#[test]
fn mark_dirty_after_note_applied_still_emits_order() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put_ranked(key(LIST, 1), None, 1, b"a");
    rows.put_ranked(key(LIST, 2), None, 2, b"b");
    engine.subscribe(list_spec()).expect("list");
    drain(&mut engine, &rows);

    rows.put_ranked(key(LIST, 1), None, 9, b"a");
    engine.note_applied(&[AppliedOp {
        key: key(LIST, 1),
        write: ParentWrite::Keep,
        previous: None,
    }]);
    engine.mark_dirty(&[key(LIST, 1)]);
    let delta = only(&drain(&mut engine, &rows)).clone();
    assert_eq!(delta.order.as_deref(), Some([2, 1].as_slice()));
}

#[test]
fn keyed_and_list_emit_the_same_edited_bytes() {
    let mut engine = QueryEngine::new();
    let mut rows = MemRows::new();
    rows.put(key(LIST, 1), b"a");
    let list = engine.subscribe(list_spec()).expect("list");
    let keyed = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 1) })
        .expect("key");
    drain(&mut engine, &rows);

    rows.put(key(LIST, 1), b"z");
    engine.note_applied(&[AppliedOp {
        key: key(LIST, 1),
        write: ParentWrite::Keep,
        previous: None,
    }]);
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
fn delta_header_is_24_bytes_and_align_8() {
    assert_eq!(core::mem::size_of::<DeltaHeader>(), 24);
    assert_eq!(core::mem::align_of::<DeltaHeader>(), 8);
    let header = DeltaHeader {
        query_id: crate::QueryId::pack(3, 1),
        cancel_gen: CancelGen::default(),
        version: 1,
        upserted_len: 1,
        removed_len: 0,
    };
    assert_eq!(header.query_id.raw(), (1 << 8) | 3);
}
