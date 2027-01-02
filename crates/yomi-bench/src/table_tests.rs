use yomi_prim::{Full, HotColdTable};

use crate::alloc::NoAllocGuard;

fn fill(table: &mut HotColdTable<u64, u64, u64>, entries: u64) {
    for key in 0..entries {
        assert_eq!(table.insert(key, key, key + 1), Ok(None));
    }
}

#[test]
fn hot_cold_reads_allocate_nothing() {
    let mut table = HotColdTable::with_capacity(8);
    fill(&mut table, 8);
    let _guard = NoAllocGuard::new();
    assert_eq!(table.hot_slice().len(), 8);
    assert_eq!(table.keys_slice().len(), 8);
    assert_eq!(table.cold_slice().len(), 8);
    assert_eq!(table.cold_at(3), Some(&4));
    assert_eq!(table.slot_of(&3), Some(3));
    assert_eq!(table.get_hot(&3), Some(&3));
    assert_eq!(table.get_cold(&3), Some(&4));
    *table.get_hot_mut(&3).unwrap() = 30;
    *table.get_cold_mut(&3).unwrap() = 40;
    assert_eq!(table.get_hot(&3), Some(&30));
    assert_eq!(table.get_cold(&3), Some(&40));
}

#[test]
fn insert_remove_after_reserve_allocate_nothing() {
    let mut table = HotColdTable::with_capacity(4);
    fill(&mut table, 4);
    {
        let _guard = NoAllocGuard::new();
        assert_eq!(table.insert(1, 9, 10), Ok(Some((1, 2))));
        assert_eq!(table.remove(&0), Some((0, 0, 1)));
        assert_eq!(table.insert(4, 4, 5), Ok(None));
        assert_eq!(table.insert(5, 5, 6), Err(Full((5, 5, 6))));
    }
    assert_eq!(table.len(), 4);
}

fn churn_guard(entries: usize, cycles: usize) {
    let mut table = HotColdTable::with_capacity(entries);
    for key in 0..entries as u64 {
        assert_eq!(table.insert(key, key, key + 1), Ok(None));
    }
    let caps = (
        table.keys_slice().len(),
        table.hot_slice().len(),
        table.cold_slice().len(),
        table.capacity(),
    );
    let mut next = entries as u64;
    {
        let _guard = NoAllocGuard::new();
        for cycle in 0..cycles {
            let slot = cycle % table.len();
            let victim = table.keys_slice()[slot];
            assert!(table.remove(&victim).is_some());
            assert_eq!(table.insert(next, next, next + 1), Ok(None));
            next = next.wrapping_add(1);
        }
        assert_eq!(table.hot_slice().len(), caps.1);
        assert_eq!(table.cold_at(0), table.get_cold(&table.keys_slice()[0]));
    }
    assert_eq!(table.len(), entries);
    assert_eq!(table.capacity(), caps.3);
}

#[test]
fn churn_5000_by_50000_allocates_nothing() {
    churn_guard(5_000, 50_000);
}

#[test]
fn churn_200_by_10000_allocates_nothing() {
    churn_guard(200, 10_000);
}
