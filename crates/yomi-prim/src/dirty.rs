#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyBitset<const WORDS: usize = 4> {
    words: [u64; WORDS],
}

impl<const WORDS: usize> Default for DirtyBitset<WORDS> {
    fn default() -> Self {
        Self { words: [0; WORDS] }
    }
}

impl<const WORDS: usize> DirtyBitset<WORDS> {
    #[inline]
    pub fn mark(&mut self, bit: usize) {
        self.edit(bit, true);
    }

    #[inline]
    pub fn clear(&mut self, bit: usize) {
        self.edit(bit, false);
    }

    #[inline]
    pub fn contains(&self, bit: usize) -> bool {
        let Some(word) = bit.checked_div(64) else {
            return false;
        };
        if word >= WORDS {
            return false;
        }
        self.words[word] & (1u64 << (bit % 64)) != 0
    }

    #[inline]
    pub fn intersects(&self, other: &Self) -> bool {
        self.words
            .iter()
            .zip(other.words.iter())
            .any(|(left, right)| left & right != 0)
    }

    #[inline]
    pub fn union_with(&mut self, other: &Self) {
        for (left, right) in self.words.iter_mut().zip(other.words.iter()) {
            *left |= *right;
        }
    }

    pub fn iter_ones(&self) -> Ones<'_, WORDS> {
        Ones {
            words: &self.words,
            index: 0,
            bits: 0,
        }
    }

    #[inline]
    pub fn clear_all(&mut self) {
        self.words = [0; WORDS];
    }

    fn edit(&mut self, bit: usize, set: bool) {
        let Some(word) = bit.checked_div(64) else {
            return;
        };
        if word >= WORDS {
            return;
        }
        let mask = 1u64 << (bit % 64);
        if set {
            self.words[word] |= mask;
        } else {
            self.words[word] &= !mask;
        }
    }
}

pub struct Ones<'a, const WORDS: usize> {
    words: &'a [u64; WORDS],
    index: usize,
    bits: u64,
}

impl<const WORDS: usize> Iterator for Ones<'_, WORDS> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        loop {
            if self.bits != 0 {
                let bit = self.bits.trailing_zeros() as usize;
                self.bits &= self.bits - 1;
                return Some(self.index.saturating_sub(1) * 64 + bit);
            }
            if self.index >= WORDS {
                return None;
            }
            self.bits = self.words[self.index];
            self.index += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DirtyBitset;

    #[test]
    fn marks_edges_and_ignores_past_the_end() {
        let mut bits = DirtyBitset::<4>::default();
        let mut other = DirtyBitset::<4>::default();
        assert!(!bits.intersects(&other));
        bits.mark(0);
        bits.mark(63);
        bits.mark(64);
        bits.mark(255);
        assert_eq!(
            bits.iter_ones().collect::<alloc::vec::Vec<_>>(),
            [0, 63, 64, 255]
        );
        other.mark(64);
        assert!(bits.intersects(&other));
        other.clear_all();
        other.mark(1);
        assert!(!bits.intersects(&other));
        bits.clear(64);
        assert_eq!(
            bits.iter_ones().collect::<alloc::vec::Vec<_>>(),
            [0, 63, 255]
        );
        bits.mark(256);
        bits.mark(usize::MAX);
        bits.clear(256);
        assert_eq!(
            bits.iter_ones().collect::<alloc::vec::Vec<_>>(),
            [0, 63, 255]
        );
        bits.clear_all();
        assert_eq!(bits.iter_ones().count(), 0);
    }

    #[test]
    fn union_with_ors_words() {
        let mut left = DirtyBitset::<4>::default();
        let mut right = DirtyBitset::<4>::default();
        left.mark(0);
        left.mark(64);
        right.mark(64);
        right.mark(255);
        left.union_with(&right);
        assert_eq!(
            left.iter_ones().collect::<alloc::vec::Vec<_>>(),
            [0, 64, 255]
        );
        assert!(left.intersects(&right));
    }

    #[test]
    fn zero_words_ignore_marks() {
        let mut bits = DirtyBitset::<0>::default();
        let other = DirtyBitset::<0>::default();
        bits.mark(0);
        assert_eq!(bits.iter_ones().count(), 0);
        assert!(!bits.intersects(&other));
    }
}
