pub mod alloc;
pub mod honesty;
pub mod wasm_gate;

mod size_asserts;

#[cfg(test)]
mod id_seal;

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod layout_probes;

#[cfg(test)]
mod b1;

#[cfg(test)]
mod id_hit;

#[cfg(test)]
mod prim_tests;

#[cfg(test)]
mod core_tests;

#[cfg(test)]
mod outbox_tests;

#[cfg(test)]
mod outbox_codec_tests;

#[cfg(test)]
mod outbox_bind_tests;

#[cfg(test)]
mod outbox_hydrate_io_tests;

#[cfg(test)]
mod outbox_review_tests;

#[cfg(test)]
mod outbox_v03_support;

#[cfg(test)]
mod outbox_v03_tests;

#[cfg(test)]
mod outbox_v04_tests;

#[cfg(test)]
mod outbox_v05_tests;

#[cfg(test)]
mod outbox_v05_tx;

#[cfg(test)]
mod outbox_v06_tests;

#[cfg(test)]
mod net_tests;

#[cfg(test)]
mod etag_tests;

#[cfg(test)]
mod flight_tests;

#[cfg(test)]
mod query_tests;

#[cfg(test)]
mod query_apply_tests;

#[cfg(test)]
mod query_delta_sqlite;

#[cfg(test)]
mod query_drain_alloc;

#[cfg(all(not(target_arch = "wasm32"), not(miri)))]
pub mod query_ivm;

#[cfg(all(not(target_arch = "wasm32"), not(miri)))]
pub mod query_ivm_patch;

#[cfg(all(not(target_arch = "wasm32"), not(miri)))]
mod query_ivm_store;

use size_asserts::layout::{
    BudgetAuthState, BudgetBlobId, BudgetCancelGen, BudgetDeltaHeader, BudgetDirtyBitset4,
    BudgetEntityKey, BudgetFrameHeader, BudgetLocalId, BudgetOutboxEntryMeta, BudgetRemoteId,
};

const _: [usize; 10] = [
    core::mem::size_of::<BudgetLocalId>(),
    core::mem::size_of::<BudgetEntityKey>(),
    core::mem::size_of::<BudgetRemoteId>(),
    core::mem::size_of::<BudgetBlobId>(),
    core::mem::size_of::<BudgetCancelGen>(),
    core::mem::size_of::<BudgetDirtyBitset4>(),
    core::mem::size_of::<BudgetFrameHeader>(),
    core::mem::size_of::<BudgetOutboxEntryMeta>(),
    core::mem::size_of::<BudgetDeltaHeader>(),
    core::mem::size_of::<BudgetAuthState>(),
];

const _: () = {
    assert!(core::mem::size_of::<yomi_query::DeltaHeader>() == 24);
    assert!(core::mem::align_of::<yomi_query::DeltaHeader>() == 8);
    assert!(
        core::mem::size_of::<yomi_query::DeltaHeader>()
            == core::mem::size_of::<BudgetDeltaHeader>()
    );
    assert!(
        core::mem::align_of::<yomi_query::DeltaHeader>()
            == core::mem::align_of::<BudgetDeltaHeader>()
    );
};
