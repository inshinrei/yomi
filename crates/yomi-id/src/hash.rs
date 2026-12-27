use core::hash::{BuildHasher, Hash, Hasher};

pub(crate) const SEED: u64 = 0x517c_c1b7_2722_0a95;

#[derive(Clone, Copy)]
pub(crate) struct IdHasher {
    state: u64,
}

impl IdHasher {
    pub(crate) const fn new() -> Self {
        Self { state: SEED }
    }
}

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.state
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.state = self.state.rotate_left(5) ^ u64::from(byte);
            self.state = self.state.wrapping_mul(SEED);
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct IdBuildHasher;

impl BuildHasher for IdBuildHasher {
    type Hasher = IdHasher;

    fn build_hasher(&self) -> IdHasher {
        IdHasher::new()
    }
}

#[inline]
pub(crate) fn hash_one<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = IdHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}
