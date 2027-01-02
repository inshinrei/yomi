use alloc::vec::Vec;
use core::hash::Hash;

use crate::hash::hash_one;

/// Fixed-capacity, tombstone-free key-to-slot index.
/// Linear probing with backward-shift deletion over one preallocated bucket array.
pub(crate) struct FixedSlotIndex<K> {
    buckets: Vec<Option<(K, usize)>>,
    len: usize,
}

impl<K> FixedSlotIndex<K>
where
    K: Eq + Hash,
{
    pub(crate) fn with_capacity(max_entries: usize) -> Self {
        let buckets = bucket_count(max_entries);
        let mut slots = Vec::with_capacity(buckets);
        slots.resize_with(buckets, || None);
        Self {
            buckets: slots,
            len: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    #[cfg(test)]
    pub(crate) fn bucket_count(&self) -> usize {
        self.buckets.len()
    }

    #[cfg(test)]
    pub(crate) fn occupied(&self) -> usize {
        self.buckets.iter().filter(|slot| slot.is_some()).count()
    }

    #[inline]
    pub(crate) fn get(&self, key: &K) -> Option<usize> {
        let mask = self.mask()?;
        let mut i = bucket_of(key, mask);
        for _ in 0..self.buckets.len() {
            match &self.buckets[i] {
                None => return None,
                Some((found, slot)) if found == key => return Some(*slot),
                Some(_) => i = (i + 1) & mask,
            }
        }
        None
    }

    pub(crate) fn insert(&mut self, key: K, slot: usize) {
        let Some(mask) = self.mask() else {
            debug_assert!(false, "insert into an empty index");
            return;
        };
        let mut i = bucket_of(&key, mask);
        for _ in 0..self.buckets.len() {
            match &self.buckets[i] {
                None => {
                    self.buckets[i] = Some((key, slot));
                    self.len += 1;
                    return;
                }
                Some((found, _)) if found == &key => {
                    self.buckets[i] = Some((key, slot));
                    return;
                }
                Some(_) => i = (i + 1) & mask,
            }
        }
        debug_assert!(false, "index insert exhausted every bucket");
    }

    pub(crate) fn set_slot(&mut self, key: &K, slot: usize) {
        let Some(mask) = self.mask() else {
            debug_assert!(false, "set_slot on an empty index");
            return;
        };
        let mut i = bucket_of(key, mask);
        for _ in 0..self.buckets.len() {
            match &mut self.buckets[i] {
                None => {
                    debug_assert!(false, "set_slot missed the key");
                    return;
                }
                Some((found, stored)) if found == key => {
                    *stored = slot;
                    return;
                }
                Some(_) => i = (i + 1) & mask,
            }
        }
        debug_assert!(false, "set_slot exhausted every bucket");
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<usize> {
        let mask = self.mask()?;
        let mut i = bucket_of(key, mask);
        for _ in 0..self.buckets.len() {
            match &self.buckets[i] {
                None => return None,
                Some((found, slot)) if found == key => {
                    let slot = *slot;
                    self.buckets[i] = None;
                    self.len -= 1;
                    self.backward_shift(i, mask);
                    return Some(slot);
                }
                Some(_) => i = (i + 1) & mask,
            }
        }
        None
    }

    fn backward_shift(&mut self, mut hole: usize, mask: usize) {
        let mut probe = hole;
        for _ in 0..self.buckets.len() {
            probe = (probe + 1) & mask;
            let Some((key, _)) = &self.buckets[probe] else {
                return;
            };
            let home = bucket_of(key, mask);
            if !can_shift(hole, probe, home) {
                continue;
            }
            self.buckets[hole] = self.buckets[probe].take();
            hole = probe;
        }
    }

    fn mask(&self) -> Option<usize> {
        self.buckets.len().checked_sub(1)
    }
}

pub(crate) fn bucket_count(max_entries: usize) -> usize {
    if max_entries == 0 {
        return 0;
    }
    match max_entries
        .checked_mul(2)
        .and_then(usize::checked_next_power_of_two)
    {
        Some(count) => count,
        None => usize::MAX,
    }
}

fn bucket_of<K: Hash + ?Sized>(key: &K, mask: usize) -> usize {
    (hash_one(key) as usize) & mask
}

/// Shift `candidate` into `hole` when `home` is not cyclically inside `(hole, candidate]`.
fn can_shift(hole: usize, candidate: usize, home: usize) -> bool {
    if hole <= candidate {
        !(hole < home && home <= candidate)
    } else {
        !(hole < home || home <= candidate)
    }
}
