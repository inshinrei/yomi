#![forbid(unsafe_code)]

mod applied;
mod delta;
mod engine;
mod interest;
mod paint;
mod rows;
mod spec;
mod window;
mod window_gap;
mod window_load;
mod window_page;
mod window_plan;
mod window_project;

pub use applied::AppliedOp;
pub use delta::{Delta, DeltaHeader, Row};
pub use engine::QueryEngine;
pub use paint::MEMBERSHIP_CAP;
pub use rows::{ListedRow, QueryRows};
pub use spec::{MAX_QUERIES, QuerySpec, REQUERY_DIRTY_THRESHOLD};
pub use window::{EvictionEdge, ListWindow, PageRequest, SortScratch, WindowSpec};

/// Packed live-query handle. `query.md` names this `u32`.
///
/// Layout: high 24 bits generation, low 8 bits dirty-bit index. Generation
/// starts at 1 and increments every time that bit is subscribed, so a stale id
/// never aliases a later query and a reused bit never repeats a previous
/// query's version space by itself. SlotMap stays the internal store.
///
/// Drain contract: hosts drain only after `apply_entity_ops` and
/// `enqueue_in_tx` commit. Lists and keyed watches read membership, `rev`, and
/// bytes from committed storage. The stamp is `entity.rev`. A bit whose 24-bit
/// generation is exhausted is retired permanently, and query capacity shrinks
/// by one.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QueryId(u32);

impl QueryId {
    pub const fn raw(self) -> u32 {
        self.0
    }

    pub(crate) const fn pack(bit: u8, generation: u32) -> Self {
        Self((generation << 8) | bit as u32)
    }

    pub(crate) const fn bit(self) -> u8 {
        self.0 as u8
    }

    #[cfg(test)]
    pub(crate) const fn test_bit(self) -> u8 {
        self.bit()
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryError {
    Full = 1,
}

const _: () = assert!(REQUERY_DIRTY_THRESHOLD.is_none());

#[cfg(all(not(test), target_pointer_width = "64"))]
const _: () =
    assert!(core::mem::size_of::<ListWindow>() == 528 && core::mem::align_of::<ListWindow>() == 8);
#[cfg(all(test, target_pointer_width = "64"))]
const _: () =
    assert!(core::mem::size_of::<ListWindow>() == 544 && core::mem::align_of::<ListWindow>() == 8);
#[cfg(all(not(test), target_pointer_width = "32"))]
const _: () =
    assert!(core::mem::size_of::<ListWindow>() == 328 && core::mem::align_of::<ListWindow>() == 8);

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<QueryId>() == 4 && align_of::<QueryId>() == 4);
    assert!(size_of::<QueryError>() == 1 && align_of::<QueryError>() == 1);
    assert!(size_of::<QuerySpec>() == 40 && align_of::<QuerySpec>() == 8);
    assert!(size_of::<EvictionEdge>() == 1 && align_of::<EvictionEdge>() == 1);
    assert!(size_of::<WindowSpec>() == 12 && align_of::<WindowSpec>() == 4);
    assert!(size_of::<PageRequest>() == 24 && align_of::<PageRequest>() == 8);
    assert!(size_of::<engine::QuerySlot>() == 48 && align_of::<engine::QuerySlot>() == 8);
    assert!(size_of::<engine::QuerySlot>() <= 128);
    assert!(size_of::<DeltaHeader>() == 24 && align_of::<DeltaHeader>() == 8);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<Row>() == 32 && align_of::<Row>() == 8);
    assert!(size_of::<Delta>() == 144 && align_of::<Delta>() == 8);
    assert!(size_of::<[u32; MAX_QUERIES]>() == 1024);
    assert!(size_of::<[u64; MAX_QUERIES]>() == 2048);
    assert!(size_of::<[Option<slotmap::DefaultKey>; MAX_QUERIES]>() == 2048);
    assert!(size_of::<QueryEngine>() == 5744 && align_of::<QueryEngine>() == 8);
    assert!(size_of::<window::Hot>() == 32 && align_of::<window::Hot>() == 8);
    assert!(size_of::<SortScratch>() == 24 && align_of::<SortScratch>() == 8);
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
    assert!(size_of::<Row>() == 24 && align_of::<Row>() == 8);
    assert!(size_of::<Delta>() == 120 && align_of::<Delta>() == 8);
    assert!(size_of::<[u32; MAX_QUERIES]>() == 1024);
    assert!(size_of::<[u64; MAX_QUERIES]>() == 2048);
    assert!(size_of::<[Option<slotmap::DefaultKey>; MAX_QUERIES]>() == 2048);
    assert!(size_of::<QueryEngine>() == 5600 && align_of::<QueryEngine>() == 8);
    assert!(size_of::<interest::InterestTable<yomi_id::EntityKind>>() == 12);
    assert!(align_of::<interest::InterestTable<yomi_id::EntityKind>>() == 4);
    assert!(size_of::<interest::InterestTable<yomi_id::EntityKey>>() == 12);
    assert!(align_of::<interest::InterestTable<yomi_id::EntityKey>>() == 4);
    assert!(size_of::<interest::InterestTable<(yomi_id::EntityKind, yomi_id::EntityKey)>>() == 12);
    assert!(align_of::<interest::InterestTable<(yomi_id::EntityKind, yomi_id::EntityKey)>>() == 4);
    assert!(size_of::<interest::BitPool>() == 260 && align_of::<interest::BitPool>() == 4);
};

#[cfg(test)]
mod delta_tests;
#[cfg(test)]
mod dirty_tests;
#[cfg(test)]
mod parent_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod test_rows;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod window_atomic_tests;
#[cfg(test)]
mod window_gap_tests;
#[cfg(test)]
mod window_prop;
#[cfg(test)]
mod window_review_tests;
#[cfg(test)]
mod window_tests;
