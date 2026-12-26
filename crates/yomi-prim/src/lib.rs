#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

mod batch;
mod cancel;
mod coalesce;
mod dirty;
mod fair;
mod hash;
mod inflight;
mod policy;
mod spsc;
mod token;

pub use batch::BatchingQueue;
pub use cancel::CancelGen;
pub use coalesce::CoalescingQueue;
pub use dirty::DirtyBitset;
pub use fair::{FairScheduler, Lane};
pub use inflight::{FlightRole, InFlightTable};
pub use policy::{Full, OverflowPolicy};
pub use slotmap::SlotMap;
pub use smallvec::SmallVec;
pub use spsc::LocalSpsc;
pub use token::TokenBucket;

const _: () = {
    assert!(core::mem::size_of::<CancelGen>() == 4);
    assert!(core::mem::align_of::<CancelGen>() == 4);
    assert!(core::mem::size_of::<DirtyBitset<4>>() == 32);
    assert!(core::mem::align_of::<DirtyBitset<4>>() == 8);
};
