#![forbid(unsafe_code)]

mod intern;
mod row;
mod scratch;
mod working_set;

pub use intern::{CappedInterner, DEFAULT_INTERNER_CAP, VocabSymbol};
pub use row::CachedRow;
pub use scratch::{BatchScratch, DEFAULT_SCRATCH_CAP_BYTES, ScratchFull};
pub use working_set::{DEFAULT_WORKING_SET_BYTES, WorkingSet};

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<CachedRow>() == size_of::<Vec<u8>>());
    assert!(align_of::<CachedRow>() == align_of::<Vec<u8>>());
    assert!(size_of::<ScratchFull>() == 0);
    assert!(align_of::<ScratchFull>() == 1);
    assert!(size_of::<VocabSymbol>() <= 32);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::align_of::<VocabSymbol>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<VocabSymbol>() <= 16);
    assert!(core::mem::align_of::<VocabSymbol>() == 4);
};

#[cfg(test)]
mod intern_tests;
#[cfg(test)]
mod scratch_tests;
#[cfg(test)]
mod working_set_tests;

#[cfg(test)]
mod tests {
    fn present() -> Option<i32> {
        Some(1)
    }

    #[test]
    fn unwrap_and_expect_are_allowed() {
        let value = present().unwrap();
        let also = present().expect("present");
        assert_eq!(value, also);
    }

    #[test]
    #[should_panic(expected = "probe")]
    fn panic_is_allowed() {
        panic!("probe");
    }
}
