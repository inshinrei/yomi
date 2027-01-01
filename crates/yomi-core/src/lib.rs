#![forbid(unsafe_code)]

mod bytes;
mod ctx;
mod effect;
mod engine;
mod error;
mod event;
mod hash;
mod intern;
mod lifecycle;
mod ports;
mod reducer;
mod row;
mod scratch;
mod work;
mod working_set;

pub use bytes::{CommandBytes, NetOutcomeBytes};
pub use ctx::StepCtx;
pub use effect::{BlobEffect, DbOp, Effect, NetEffect, ParentWrite, RankWrite, ReadSpec};
pub use engine::{
    CoreEngine, DEFAULT_LANE_CAPS, DEFAULT_LANE_WEIGHTS, DEFAULT_MAX_EFFECTS_PER_STEP,
    DEFAULT_MAX_QUEUED_BYTES, DEFAULT_MAX_WORK_ITEM_BYTES,
};
pub use error::CoreError;
pub use event::{DirtyKeys, Event};
pub use hash::StateHasher;
pub use intern::{CappedInterner, DEFAULT_INTERNER_BYTES, DEFAULT_INTERNER_CAP, VocabSymbol};
pub use lifecycle::{LifecycleEvent, LifecycleState};
pub use ports::{ClockPort, RngPort};
pub use reducer::{DomainReducer, NoopReducer};
pub use row::CachedRow;
pub use scratch::{BatchScratch, DEFAULT_SCRATCH_CAP_BYTES, ScratchFull};
pub use work::PendingWork;
pub use working_set::{DEFAULT_WORKING_SET_BYTES, WorkingSet};
pub use yomi_prim::{FairScheduler, Lane};

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(align_of::<CachedRow>() == 8);
    assert!(size_of::<ScratchFull>() == 0);
    assert!(align_of::<ScratchFull>() == 1);
    assert!(size_of::<CoreError>() == 1 && align_of::<CoreError>() == 1);
    assert!(size_of::<BlobEffect>() == 24 && align_of::<BlobEffect>() == 8);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<CachedRow>() == 32 && align_of::<CachedRow>() == 8);
    assert!(size_of::<WorkingSet>() == 208 && align_of::<WorkingSet>() == 8);
    assert!(size_of::<BatchScratch>() == 40 && align_of::<BatchScratch>() == 8);
    assert!(size_of::<CappedInterner>() == 152 && align_of::<CappedInterner>() == 8);
    assert!(size_of::<VocabSymbol>() == 24 && align_of::<VocabSymbol>() == 8);
    assert!(size_of::<LifecycleEvent>() == 16 && align_of::<LifecycleEvent>() == 8);
    assert!(size_of::<LifecycleState>() == 16 && align_of::<LifecycleState>() == 8);
    assert!(size_of::<CommandBytes>() == 24 && align_of::<CommandBytes>() == 8);
    assert!(size_of::<NetOutcomeBytes>() == 24 && align_of::<NetOutcomeBytes>() == 8);
    assert!(size_of::<DbOp>() == 80 && align_of::<DbOp>() == 8);
    assert!(size_of::<ReadSpec>() == 24 && align_of::<ReadSpec>() == 8);
    assert!(size_of::<NetEffect>() == 32 && align_of::<NetEffect>() == 8);
    assert!(size_of::<PendingWork>() == 32 && align_of::<PendingWork>() == 8);
    assert!(size_of::<Event>() == 152 && align_of::<Event>() == 8);
    assert!(size_of::<Effect>() == 40 && align_of::<Effect>() == 8);
    assert!(size_of::<DirtyKeys>() == 144 && align_of::<DirtyKeys>() == 8);
    assert!(size_of::<StepCtx<'_>>() == 120 && align_of::<StepCtx<'_>>() == 8);
    assert!(
        size_of::<CoreEngine<NoopReducer>>() == 664 && align_of::<CoreEngine<NoopReducer>>() == 8
    );
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<CachedRow>() == 24 && align_of::<CachedRow>() == 8);
    assert!(size_of::<WorkingSet>() == 152 && align_of::<WorkingSet>() == 8);
    assert!(size_of::<BatchScratch>() == 24 && align_of::<BatchScratch>() == 8);
    assert!(size_of::<CappedInterner>() == 96 && align_of::<CappedInterner>() == 8);
    assert!(size_of::<VocabSymbol>() == 12 && align_of::<VocabSymbol>() == 4);
    assert!(size_of::<LifecycleEvent>() == 16 && align_of::<LifecycleEvent>() == 8);
    assert!(size_of::<LifecycleState>() == 16 && align_of::<LifecycleState>() == 8);
    assert!(size_of::<CommandBytes>() == 12 && align_of::<CommandBytes>() == 4);
    assert!(size_of::<NetOutcomeBytes>() == 12 && align_of::<NetOutcomeBytes>() == 4);
    assert!(size_of::<DbOp>() == 72 && align_of::<DbOp>() == 8);
    assert!(size_of::<ReadSpec>() == 24 && align_of::<ReadSpec>() == 8);
    assert!(size_of::<NetEffect>() == 24 && align_of::<NetEffect>() == 8);
    assert!(size_of::<PendingWork>() == 16 && align_of::<PendingWork>() == 4);
    assert!(size_of::<Event>() == 152 && align_of::<Event>() == 8);
    assert!(size_of::<Effect>() == 32 && align_of::<Effect>() == 8);
    assert!(size_of::<DirtyKeys>() == 144 && align_of::<DirtyKeys>() == 8);
    assert!(size_of::<StepCtx<'_>>() == 72 && align_of::<StepCtx<'_>>() == 8);
    assert!(
        size_of::<CoreEngine<NoopReducer>>() == 440 && align_of::<CoreEngine<NoopReducer>>() == 8
    );
};

#[cfg(test)]
mod engine_limit_tests;
#[cfg(test)]
mod engine_tests;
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
