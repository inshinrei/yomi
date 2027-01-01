use yomi_prim::DirtyBitset;

use crate::spec::MAX_QUERIES;

/// Fixed-capacity map from an interest key to the queries that watch it.
pub(crate) struct InterestTable<K> {
    entries: Vec<(K, DirtyBitset<4>)>,
}

impl<K: Copy + Eq> InterestTable<K> {
    pub(crate) fn with_capacity() -> Self {
        Self {
            entries: Vec::with_capacity(MAX_QUERIES),
        }
    }

    pub(crate) fn get(&self, key: K) -> Option<DirtyBitset<4>> {
        self.entries
            .iter()
            .find(|(held, _)| *held == key)
            .map(|(_, bits)| *bits)
    }

    pub(crate) fn insert_bit(&mut self, key: K, bit: usize) {
        if let Some((_, bits)) = self.entries.iter_mut().find(|(held, _)| *held == key) {
            bits.mark(bit);
            return;
        }
        debug_assert!(self.entries.len() < MAX_QUERIES);
        let mut bits = DirtyBitset::default();
        bits.mark(bit);
        self.entries.push((key, bits));
    }

    pub(crate) fn remove_bit(&mut self, key: K, bit: usize) {
        let Some(index) = self.entries.iter().position(|(held, _)| *held == key) else {
            return;
        };
        self.entries[index].1.clear(bit);
        if self.entries[index].1.iter_ones().next().is_none() {
            self.entries.swap_remove(index);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Occupied query bits. A freed bit is cleared before it can be reused.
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
