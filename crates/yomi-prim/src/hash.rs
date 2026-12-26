use core::hash::{BuildHasher, Hash, Hasher};

pub(crate) const SEED: u64 = 0x517c_c1b7_2722_0a95;

#[derive(Clone, Copy)]
pub(crate) struct PrimHasher {
    state: u64,
}

impl PrimHasher {
    pub(crate) const fn new() -> Self {
        Self { state: SEED }
    }
}

impl Hasher for PrimHasher {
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
pub(crate) struct PrimBuildHasher;

impl BuildHasher for PrimBuildHasher {
    type Hasher = PrimHasher;

    fn build_hasher(&self) -> PrimHasher {
        PrimHasher::new()
    }
}

#[inline]
pub(crate) fn hash_one<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = PrimHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}
