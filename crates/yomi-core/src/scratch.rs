use bumpalo::Bump;
use yomi_prim::Counter;

pub const DEFAULT_SCRATCH_CAP_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScratchFull;

pub struct BatchScratch {
    bump: Bump,
    cap: usize,
    resets: u64,
}

impl Default for BatchScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl BatchScratch {
    pub fn new() -> Self {
        Self::with_cap(DEFAULT_SCRATCH_CAP_BYTES)
    }

    pub fn with_cap(cap: usize) -> Self {
        let bump = if cap == 0 {
            Bump::new()
        } else {
            Bump::with_capacity(cap)
        };
        let slab = bump.allocated_bytes().max(cap);
        bump.set_allocation_limit(Some(slab));
        Self {
            bump,
            cap,
            resets: 0,
        }
    }

    pub fn cap_bytes(&self) -> usize {
        self.cap
    }

    pub fn allocated_bytes(&self) -> usize {
        self.bump.allocated_bytes()
    }

    pub fn count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::ScratchResets => self.resets,
            _ => 0,
        }
    }

    pub fn try_alloc<T: Copy>(&self, value: T) -> Result<&mut T, ScratchFull> {
        self.bump.try_alloc(value).map_err(|_| ScratchFull)
    }

    pub fn try_alloc_slice_copy<T: Copy>(&self, src: &[T]) -> Result<&mut [T], ScratchFull> {
        self.bump.try_alloc_slice_copy(src).map_err(|_| ScratchFull)
    }

    pub fn try_alloc_str(&self, src: &str) -> Result<&mut str, ScratchFull> {
        self.bump.try_alloc_str(src).map_err(|_| ScratchFull)
    }

    pub fn reset(&mut self) {
        self.bump.reset();
        self.resets = self.resets.saturating_add(1);
    }
}

const _: () = {
    assert!(core::mem::size_of::<ScratchFull>() == 0);
    assert!(core::mem::align_of::<ScratchFull>() == 1);
};
