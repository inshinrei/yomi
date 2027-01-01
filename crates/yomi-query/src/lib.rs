#![forbid(unsafe_code)]

mod apply;
mod engine;
mod interest;
mod note;
mod spec;

pub use apply::{EntityRows, apply_and_note};
pub use engine::QueryEngine;
pub use note::{QueryNote, QueryRows};
pub use spec::{MAX_QUERIES, QuerySpec};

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
    assert!(size_of::<QuerySpec>() == 32 && align_of::<QuerySpec>() == 8);
    assert!(size_of::<engine::QuerySlot>() == 40 && align_of::<engine::QuerySlot>() == 8);
    assert!(size_of::<engine::QuerySlot>() <= 128);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<QueryNote>() == 64 && align_of::<QueryNote>() == 8);
    assert!(size_of::<QueryEngine>() == 2472 && align_of::<QueryEngine>() == 8);
    assert!(size_of::<interest::InterestTable<yomi_id::EntityKind>>() == 24);
    assert!(align_of::<interest::InterestTable<yomi_id::EntityKind>>() == 8);
    assert!(size_of::<interest::InterestTable<yomi_id::EntityKey>>() == 24);
    assert!(align_of::<interest::InterestTable<yomi_id::EntityKey>>() == 8);
    assert!(size_of::<interest::InterestTable<(yomi_id::EntityKind, yomi_id::EntityKey)>>() == 24);
    assert!(align_of::<interest::InterestTable<(yomi_id::EntityKind, yomi_id::EntityKey)>>() == 8);
    assert!(size_of::<interest::BitPool>() == 264 && align_of::<interest::BitPool>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<QueryNote>() == 56 && align_of::<QueryNote>() == 8);
    assert!(size_of::<QueryEngine>() == 2408 && align_of::<QueryEngine>() == 8);
    assert!(size_of::<interest::InterestTable<yomi_id::EntityKind>>() == 12);
    assert!(align_of::<interest::InterestTable<yomi_id::EntityKind>>() == 4);
    assert!(size_of::<interest::InterestTable<yomi_id::EntityKey>>() == 12);
    assert!(align_of::<interest::InterestTable<yomi_id::EntityKey>>() == 4);
    assert!(size_of::<interest::InterestTable<(yomi_id::EntityKind, yomi_id::EntityKey)>>() == 12);
    assert!(align_of::<interest::InterestTable<(yomi_id::EntityKind, yomi_id::EntityKey)>>() == 4);
    assert!(size_of::<interest::BitPool>() == 260 && align_of::<interest::BitPool>() == 4);
};

#[cfg(test)]
mod dirty_tests;
#[cfg(test)]
mod parent_store;
#[cfg(test)]
mod parent_tests;
#[cfg(test)]
mod tests;
