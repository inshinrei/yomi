use yomi_id::{EntityKey, EntityKind};
use yomi_prim::Counter;

use crate::{CachedRow, WorkingSet};

fn key(id: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(1),
        local_raw: id,
    }
}

fn row(bytes: usize) -> CachedRow {
    CachedRow::from_vec(vec![7; bytes])
}

fn soak_n() -> usize {
    if cfg!(miri) { 96 } else { 50_000 }
}

#[test]
fn defaults_and_empty_budget() {
    let set = WorkingSet::new();
    assert_eq!(set.budget_bytes(), crate::DEFAULT_WORKING_SET_BYTES);
    assert!(set.is_empty());
    assert_eq!(set.len(), 0);
    assert_eq!(set.estimated_bytes(), 0);

    let mut zero = WorkingSet::with_byte_budget(0);
    zero.upsert(key(1), row(8));
    assert!(zero.is_empty());
    assert_eq!(zero.estimated_bytes(), 0);
    assert_eq!(zero.count(Counter::CacheEvictions), 0);
}

#[test]
fn upsert_replace_and_remove_update_weight() {
    let mut set = WorkingSet::with_byte_budget(4_096);
    set.upsert(key(1), row(16));
    let first = set.estimated_bytes();
    assert!(first > 0);
    assert_eq!(set.len(), 1);
    set.upsert(key(1), row(64));
    assert_eq!(set.len(), 1);
    assert!(set.estimated_bytes() > first);
    assert_eq!(set.count(Counter::CacheEvictions), 0);
    let removed = set.remove(key(1)).unwrap();
    assert_eq!(removed.payload().len(), 64);
    assert!(set.is_empty());
    assert_eq!(set.estimated_bytes(), 0);
    assert_eq!(set.count(Counter::CacheEvictions), 0);
}

#[test]
fn oversized_row_is_rejected() {
    let mut set = WorkingSet::with_byte_budget(256);
    set.upsert(key(1), row(8));
    let before = set.estimated_bytes();
    let evictions = set.count(Counter::CacheEvictions);
    set.upsert(key(2), row(4_096));
    assert!(set.get(key(2)).is_none());
    set.upsert(key(1), row(4_096));
    assert_eq!(set.get(key(1)).unwrap().payload().len(), 8);
    assert_eq!(set.len(), 1);
    assert_eq!(set.estimated_bytes(), before);
    assert_eq!(set.count(Counter::CacheEvictions), evictions);
    assert!(set.estimated_bytes() <= set.budget_bytes());
}

#[test]
fn admission_band_keeps_existing_row() {
    let budget = 4_096usize;
    let mut set = WorkingSet::with_byte_budget(budget);
    set.upsert(key(1), row(16));
    assert!(set.get(key(1)).is_some());
    let kept = set.get(key(1)).unwrap().payload().len();
    let band = row(3_900);
    let weight = band.estimated_bytes();
    assert!(weight > budget * 97 / 100);
    assert!(weight <= budget);
    let evictions = set.count(Counter::CacheEvictions);
    set.upsert(key(1), band);
    assert_eq!(kept, 16);
    assert_eq!(set.get(key(1)).unwrap().payload().len(), 16);
    assert_eq!(set.len(), 1);
    assert_eq!(set.count(Counter::CacheEvictions), evictions);

    let mut fresh = WorkingSet::with_byte_budget(budget);
    fresh.upsert(key(2), row(3_900));
    assert!(fresh.get(key(2)).is_none());
    assert!(fresh.is_empty());
    assert_eq!(fresh.count(Counter::CacheEvictions), 0);

    let admitted = row(3_800);
    assert!(admitted.estimated_bytes() <= budget * 97 / 100);
    fresh.upsert(key(2), admitted);
    assert_eq!(fresh.get(key(2)).unwrap().payload().len(), 3_800);
}

#[test]
fn history_scan_keeps_hot_recents() {
    let mut set = WorkingSet::with_byte_budget(8_192);
    for id in 1..=6 {
        set.upsert(key(id), row(48));
        assert!(set.get(key(id)).is_some());
        assert!(set.get(key(id)).is_some());
    }
    let scan = if cfg!(miri) { 80 } else { 2_000 };
    for id in 100..(100 + scan) {
        set.upsert(key(id), row(48));
        assert!(set.estimated_bytes() <= set.budget_bytes());
    }
    for id in 1..=6 {
        assert!(set.get(key(id)).is_some(), "hot {id} was evicted");
    }
    assert!(set.count(Counter::CacheEvictions) > 0);
}

#[test]
fn soak_holds_the_byte_ceiling() {
    let mut set = WorkingSet::with_byte_budget(4_096);
    for id in 0..soak_n() as u64 {
        set.upsert(key(id), row(32));
        let _ = set.get(key(id % 16));
        assert!(set.estimated_bytes() <= set.budget_bytes());
    }
    assert!(set.count(Counter::CacheEvictions) > 0);
}
