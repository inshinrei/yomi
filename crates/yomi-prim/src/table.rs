use alloc::vec::Vec;
use core::hash::Hash;

use crate::index::FixedSlotIndex;
use crate::policy::Full;

/// Bounded hot/cold table: dense swap-remove columns plus a key-to-slot index.
///
/// Slot indices are `usize` and valid only until the next [`Self::remove`].
/// Persistent state stores `K`, never a slot.
///
/// Size: four `Vec` headers + `FixedSlotIndex::{buckets,len}` + `max_entries`.
/// 64-bit: 112 B (align 8). 32-bit: 56 B (align 4).
pub struct HotColdTable<K, H, C> {
    keys: Vec<K>,
    hot: Vec<H>,
    cold: Vec<C>,
    index: FixedSlotIndex<K>,
    max_entries: usize,
}

impl<K, H, C> HotColdTable<K, H, C>
where
    K: Eq + Hash + Clone,
{
    /// Reserves `max_entries` in every column and allocates the index buckets once.
    ///
    /// `max_entries == 0` is allowed: the table stays empty and every new key is `Full`.
    /// `capacity()` is the value passed here. A request whose columns or buckets cannot
    /// be allocated fails at reservation, the same way any other `Vec` would.
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            keys: Vec::with_capacity(max_entries),
            hot: Vec::with_capacity(max_entries),
            cold: Vec::with_capacity(max_entries),
            index: FixedSlotIndex::with_capacity(max_entries),
            max_entries,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Hard cap from [`Self::with_capacity`], not the allocator's spare capacity.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.max_entries
    }

    /// Existing key: replace hot and cold in place and keep the slot.
    /// New key below the cap: append. New key at the cap: `Err(Full((k, hot, cold)))`.
    #[allow(clippy::type_complexity)] // approved `HotColdTable::insert` signature
    pub fn insert(&mut self, k: K, hot: H, cold: C) -> Result<Option<(H, C)>, Full<(K, H, C)>> {
        if let Some(slot) = self.index.get(&k) {
            debug_assert!(slot < self.hot.len() && slot < self.cold.len());
            let old_hot = core::mem::replace(&mut self.hot[slot], hot);
            let old_cold = core::mem::replace(&mut self.cold[slot], cold);
            return Ok(Some((old_hot, old_cold)));
        }
        if self.keys.len() >= self.max_entries {
            return Err(Full((k, hot, cold)));
        }
        let slot = self.keys.len();
        self.index.insert(k.clone(), slot);
        self.keys.push(k);
        self.hot.push(hot);
        self.cold.push(cold);
        Ok(None)
    }

    /// Swap-remove: move the last entry into the freed slot and rewrite that key's index slot.
    pub fn remove(&mut self, k: &K) -> Option<(K, H, C)> {
        let slot = self.slot_of(k)?;
        debug_assert!(slot < self.keys.len());
        let last = self.keys.len() - 1;
        let removed = self.index.remove(k);
        debug_assert_eq!(removed, Some(slot));
        let key = self.keys.swap_remove(slot);
        let hot = self.hot.swap_remove(slot);
        let cold = self.cold.swap_remove(slot);
        if slot != last {
            self.index.set_slot(&self.keys[slot], slot);
        }
        Some((key, hot, cold))
    }

    #[inline]
    pub fn get_hot(&self, k: &K) -> Option<&H> {
        let slot = self.slot_of(k)?;
        self.hot.get(slot)
    }

    #[inline]
    pub fn get_hot_mut(&mut self, k: &K) -> Option<&mut H> {
        let slot = self.slot_of(k)?;
        self.hot.get_mut(slot)
    }

    #[inline]
    pub fn get_cold(&self, k: &K) -> Option<&C> {
        let slot = self.slot_of(k)?;
        self.cold.get(slot)
    }

    #[inline]
    pub fn get_cold_mut(&mut self, k: &K) -> Option<&mut C> {
        let slot = self.slot_of(k)?;
        self.cold.get_mut(slot)
    }

    #[inline]
    pub fn hot_slice(&self) -> &[H] {
        &self.hot
    }

    #[inline]
    pub fn keys_slice(&self) -> &[K] {
        &self.keys
    }

    #[inline]
    pub fn cold_slice(&self) -> &[C] {
        &self.cold
    }

    /// Cold payload at a slot from a hot scan, without hashing the key.
    #[inline]
    pub fn cold_at(&self, slot: usize) -> Option<&C> {
        self.cold.get(slot)
    }

    /// Slot of `k` for the current scan or mutation batch only. Invalid after the next `remove`.
    #[inline]
    pub fn slot_of(&self, k: &K) -> Option<usize> {
        self.index.get(k)
    }

    #[cfg(test)]
    pub(crate) fn index_len(&self) -> usize {
        self.index.len()
    }

    #[cfg(test)]
    pub(crate) fn index_buckets(&self) -> usize {
        self.index.bucket_count()
    }

    #[cfg(test)]
    pub(crate) fn index_occupied(&self) -> usize {
        self.index.occupied()
    }

    #[cfg(test)]
    pub(crate) fn backing_caps(&self) -> (usize, usize, usize, usize) {
        (
            self.keys.capacity(),
            self.hot.capacity(),
            self.cold.capacity(),
            self.index.bucket_count(),
        )
    }
}
