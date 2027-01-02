use crate::policy::Full;
use crate::table::HotColdTable;
use crate::table_check::assert_invariants;

#[test]
fn zero_capacity_rejects_every_new_key() {
    let mut table = HotColdTable::<u32, u32, u32>::with_capacity(0);
    assert!(table.is_empty());
    assert_eq!(table.len(), 0);
    assert_eq!(table.capacity(), 0);
    assert_eq!(table.index_buckets(), 0);
    assert_eq!(table.insert(1, 10, 100), Err(Full((1, 10, 100))));
    assert!(table.is_empty());
    assert_eq!(table.slot_of(&1), None);
    assert_eq!(table.remove(&1), None);
    assert_invariants(&table);
}

#[test]
fn insert_replace_remove_and_swap() {
    let mut table = HotColdTable::with_capacity(3);
    assert_eq!(table.insert(1, 10, 100), Ok(None));
    assert_eq!(table.insert(2, 20, 200), Ok(None));
    assert_eq!(table.insert(3, 30, 300), Ok(None));
    assert_eq!(table.insert(4, 40, 400), Err(Full((4, 40, 400))));
    assert_eq!(table.len(), 3);
    assert_eq!(table.insert(2, 21, 201), Ok(Some((20, 200))));
    assert_eq!(table.get_hot(&2), Some(&21));
    assert_eq!(table.get_cold(&2), Some(&201));
    assert_eq!(table.slot_of(&2), Some(1));

    assert_eq!(table.remove(&1), Some((1, 10, 100)));
    assert_eq!(table.keys_slice(), &[3, 2]);
    assert_eq!(table.hot_slice(), &[30, 21]);
    assert_eq!(table.cold_slice(), &[300, 201]);
    assert_eq!(table.slot_of(&3), Some(0));
    assert_eq!(table.cold_at(0), Some(&300));
    assert_eq!(table.remove(&9), None);
    assert_invariants(&table);

    *table.get_hot_mut(&2).unwrap() = 22;
    *table.get_cold_mut(&2).unwrap() = 202;
    assert_eq!(table.get_hot(&2), Some(&22));
    assert_eq!(table.get_cold(&2), Some(&202));
}

#[test]
fn clone_key_need_not_be_copy() {
    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    struct Key(u32);

    let mut table = HotColdTable::with_capacity(2);
    assert_eq!(table.insert(Key(1), 1, 10), Ok(None));
    assert_eq!(table.insert(Key(1), 2, 20), Ok(Some((1, 10))));
    assert_eq!(table.get_hot(&Key(1)), Some(&2));
    assert_eq!(table.remove(&Key(1)), Some((Key(1), 2, 20)));
    assert!(table.is_empty());
}

#[test]
fn remove_last_slot_does_not_rewrite() {
    let mut table = HotColdTable::with_capacity(2);
    assert_eq!(table.insert(1, 1, 1), Ok(None));
    assert_eq!(table.insert(2, 2, 2), Ok(None));
    assert_eq!(table.remove(&2), Some((2, 2, 2)));
    assert_eq!(table.keys_slice(), &[1]);
    assert_eq!(table.slot_of(&1), Some(0));
    assert_invariants(&table);
}

#[test]
fn bucket_count_matches_the_spec() {
    for (max_entries, buckets) in [(0, 0), (1, 2), (3, 8), (8, 16), (9, 32)] {
        assert_eq!(crate::index::bucket_count(max_entries), buckets);
        let table = HotColdTable::<u32, u32, u32>::with_capacity(max_entries);
        assert_eq!(table.index_buckets(), buckets);
    }
}

#[test]
fn replace_at_cap_succeeds() {
    let mut table = HotColdTable::with_capacity(1);
    assert_eq!(table.insert(7, 1, 2), Ok(None));
    assert_eq!(table.insert(7, 3, 4), Ok(Some((1, 2))));
    assert_eq!(table.insert(8, 5, 6), Err(Full((8, 5, 6))));
    assert_eq!(table.get_hot(&7), Some(&3));
    assert_eq!(table.get_cold(&7), Some(&4));
    assert_invariants(&table);
}
