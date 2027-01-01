use yomi_prim::DirtyBitset;

use crate::spec::MAX_QUERIES;

/// Sorted fixed-capacity map from an interest key to the queries that watch it.
/// Lookup is `O(log n)` and never allocates after `with_capacity`. Insert and
/// remove shift to keep the order; those paths are subscribe and unsubscribe.
pub(crate) struct InterestTable<K> {
    entries: Vec<(K, DirtyBitset<4>)>,
}

impl<K: Copy + Ord> InterestTable<K> {
    pub(crate) fn with_capacity() -> Self {
        Self {
            entries: Vec::with_capacity(MAX_QUERIES),
        }
    }

    pub(crate) fn get(&self, key: K) -> Option<DirtyBitset<4>> {
        self.find(key).ok().map(|index| self.entries[index].1)
    }

    pub(crate) fn insert_bit(&mut self, key: K, bit: usize) {
        match self.find(key) {
            Ok(index) => self.entries[index].1.mark(bit),
            Err(index) => {
                debug_assert!(self.entries.len() < MAX_QUERIES);
                let mut bits = DirtyBitset::default();
                bits.mark(bit);
                self.entries.insert(index, (key, bits));
            }
        }
    }

    pub(crate) fn remove_bit(&mut self, key: K, bit: usize) {
        let Ok(index) = self.find(key) else {
            return;
        };
        self.entries[index].1.clear(bit);
        if self.entries[index].1.iter_ones().next().is_none() {
            self.entries.remove(index);
        }
    }

    fn find(&self, key: K) -> Result<usize, usize> {
        self.entries.binary_search_by_key(&key, |(held, _)| *held)
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Occupied query bits. A freed bit is cleared before it can be reused.
/// An exhausted generation is retired: the bit never returns here, and
/// capacity shrinks by one.
pub(crate) struct BitPool {
    free: [u8; MAX_QUERIES],
    free_len: usize,
}

impl BitPool {
    pub(crate) fn new() -> Self {
        let mut free = [0u8; MAX_QUERIES];
        for (index, slot) in free.iter_mut().enumerate() {
            *slot = index as u8;
        }
        Self {
            free,
            free_len: MAX_QUERIES,
        }
    }

    pub(crate) fn take(&mut self) -> Option<u8> {
        let next = self.free_len.checked_sub(1)?;
        self.free_len = next;
        Some(self.free[next])
    }

    pub(crate) fn give(&mut self, bit: u8) {
        debug_assert!(self.free_len < MAX_QUERIES);
        self.free[self.free_len] = bit;
        self.free_len += 1;
    }

    #[cfg(test)]
    pub(crate) fn is_full(&self) -> bool {
        self.free_len == MAX_QUERIES
    }
}
