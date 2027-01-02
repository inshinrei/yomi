#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

mod batch;
mod cancel;
mod coalesce;
mod dirty;
mod fair;
mod hash;
mod index;
mod inflight;
mod policy;
mod spsc;
mod table;
mod token;

#[cfg(test)]
mod table_check;
#[cfg(test)]
mod table_churn;
#[cfg(test)]
mod table_collide;
#[cfg(test)]
mod table_prop;
#[cfg(test)]
mod table_tests;

pub use batch::BatchingQueue;
pub use cancel::CancelGen;
pub use coalesce::CoalescingQueue;
pub use dirty::DirtyBitset;
pub use fair::{FairScheduler, Lane};
pub use inflight::{FlightRole, InFlightTable, Leave};
pub use policy::{Counter, Full, OverflowPolicy};
pub use slotmap::SlotMap;
pub use smallvec::SmallVec;
pub use spsc::LocalSpsc;
pub use table::HotColdTable;
pub use token::TokenBucket;

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<CancelGen>() == 4);
    assert!(align_of::<CancelGen>() == 4);
    assert!(size_of::<DirtyBitset<4>>() == 32);
    assert!(align_of::<DirtyBitset<4>>() == 8);
    assert!(size_of::<TokenBucket>() == 40);
    assert!(align_of::<TokenBucket>() == 8);
    assert!(size_of::<Lane>() == 1 && align_of::<Lane>() == 1);
    assert!(size_of::<FlightRole>() == 1 && align_of::<FlightRole>() == 1);
    assert!(size_of::<Leave>() == 1 && align_of::<Leave>() == 1);
    assert!(size_of::<OverflowPolicy>() == 1 && align_of::<OverflowPolicy>() == 1);
    assert!(size_of::<Counter>() == 1 && align_of::<Counter>() == 1);
    assert!(size_of::<Full<u64>>() == 8 && align_of::<Full<u64>>() == 8);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<CoalescingQueue<u64, u64>>() == 112);
    assert!(align_of::<CoalescingQueue<u64, u64>>() == 8);
    assert!(size_of::<BatchingQueue<u64>>() == 96);
    assert!(align_of::<BatchingQueue<u64>>() == 8);
    assert!(size_of::<FairScheduler<u64>>() == 184);
    assert!(align_of::<FairScheduler<u64>>() == 8);
    assert!(size_of::<InFlightTable<u64, u64>>() == 48);
    assert!(align_of::<InFlightTable<u64, u64>>() == 8);
    assert!(size_of::<LocalSpsc<u64>>() == 56);
    assert!(align_of::<LocalSpsc<u64>>() == 8);
    assert!(size_of::<HotColdTable<u64, u64, u64>>() == 112);
    assert!(align_of::<HotColdTable<u64, u64, u64>>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<CoalescingQueue<u64, u64>>() == 80);
    assert!(align_of::<CoalescingQueue<u64, u64>>() == 8);
    assert!(size_of::<BatchingQueue<u64>>() == 64);
    assert!(align_of::<BatchingQueue<u64>>() == 8);
    assert!(size_of::<FairScheduler<u64>>() == 104);
    assert!(align_of::<FairScheduler<u64>>() == 8);
    assert!(size_of::<InFlightTable<u64, u64>>() == 32);
    assert!(align_of::<InFlightTable<u64, u64>>() == 8);
    assert!(size_of::<LocalSpsc<u64>>() == 32);
    assert!(align_of::<LocalSpsc<u64>>() == 8);
    assert!(size_of::<HotColdTable<u64, u64, u64>>() == 56);
    assert!(align_of::<HotColdTable<u64, u64, u64>>() == 4);
};
