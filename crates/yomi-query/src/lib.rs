#![forbid(unsafe_code)]

mod engine;
mod note;
mod spec;

pub use engine::QueryEngine;
pub use note::{QueryNote, QueryRows};
pub use spec::{DirtyKey, MAX_QUERIES, QuerySpec};

/// Generational SlotMap handle. A stale id never aliases a later subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QueryId(slotmap::DefaultKey);

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryError {
    Full = 1,
}

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<QueryId>() == 8 && align_of::<QueryId>() == 4);
    assert!(size_of::<QueryError>() == 1 && align_of::<QueryError>() == 1);
    assert!(size_of::<DirtyKey>() == 40 && align_of::<DirtyKey>() == 8);
    assert!(size_of::<QuerySpec>() == 32 && align_of::<QuerySpec>() == 8);
    assert!(size_of::<engine::QuerySlot>() == 40 && align_of::<engine::QuerySlot>() == 8);
    assert!(size_of::<engine::QuerySlot>() <= 128);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<QueryNote>() == 64 && align_of::<QueryNote>() == 8);
    assert!(size_of::<QueryEngine>() == 32 && align_of::<QueryEngine>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<QueryNote>() == 56 && align_of::<QueryNote>() == 8);
    assert!(size_of::<QueryEngine>() == 20 && align_of::<QueryEngine>() == 4);
};

#[cfg(test)]
mod tests;
