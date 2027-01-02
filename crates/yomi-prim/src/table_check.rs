use core::fmt::Debug;
use core::hash::Hash;

use crate::index::bucket_count;
use crate::table::HotColdTable;

pub(crate) fn assert_invariants<K, H, C>(table: &HotColdTable<K, H, C>)
where
    K: Eq + Hash + Clone + Debug,
    H: Debug + PartialEq,
    C: Debug + PartialEq,
{
    assert_eq!(table.keys_slice().len(), table.hot_slice().len());
    assert_eq!(table.keys_slice().len(), table.cold_slice().len());
    assert_eq!(table.keys_slice().len(), table.index_len());
    assert_eq!(table.len(), table.keys_slice().len());
    assert!(table.len() <= table.capacity());
    assert_eq!(table.index_occupied(), table.index_len());
    assert_eq!(table.index_buckets(), bucket_count(table.capacity()));
    for (slot, key) in table.keys_slice().iter().enumerate() {
        assert_eq!(table.slot_of(key), Some(slot));
        assert_eq!(table.get_hot(key), table.hot_slice().get(slot));
        assert_eq!(table.get_cold(key), table.cold_slice().get(slot));
        assert_eq!(table.cold_at(slot), table.get_cold(key));
    }
    assert_eq!(table.cold_at(table.len()), None);
}

pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub(crate) fn usize(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() as usize) % n
        }
    }
}
