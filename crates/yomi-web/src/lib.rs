#![forbid(unsafe_code)]

mod choice;

#[cfg(target_arch = "wasm32")]
mod blob;
#[cfg(target_arch = "wasm32")]
mod cipher;
#[cfg(target_arch = "wasm32")]
mod open_db;
#[cfg(target_arch = "wasm32")]
mod outbox;
#[cfg(target_arch = "wasm32")]
mod probe;
#[cfg(all(target_arch = "wasm32", feature = "test-harness"))]
mod rank_upgrade;
#[cfg(target_arch = "wasm32")]
mod rows;
#[cfg(target_arch = "wasm32")]
mod rows_page;
#[cfg(target_arch = "wasm32")]
mod sql;
#[cfg(target_arch = "wasm32")]
mod sql_ack;
#[cfg(target_arch = "wasm32")]
mod sql_high;
#[cfg(target_arch = "wasm32")]
mod sql_poll;
#[cfg(target_arch = "wasm32")]
mod sql_rewrite;
#[cfg(target_arch = "wasm32")]
mod sql_tx;
#[cfg(target_arch = "wasm32")]
mod sql_upload;
#[cfg(target_arch = "wasm32")]
mod store;

pub use choice::{
    Backend, Intent, OpenRequest, Probe, ProbeFail, ProfileId, Refusal, reject_disabled_key, select,
};

#[cfg(target_arch = "wasm32")]
pub use blob::WebBlobs;
#[cfg(all(target_arch = "wasm32", feature = "test-harness"))]
#[doc(hidden)]
pub use rank_upgrade::v10_upgrades_to_covering_rank_indexes;
#[cfg(target_arch = "wasm32")]
pub use store::WebStore;

#[cfg(test)]
mod tests_choice;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests_page;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests_rank;

const _: () = assert!(yomi_storage::ID_TEXT_MAX_BYTES == yomi_id::REMOTE_TEXT_MAX_BYTES);

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<Backend>() == 1 && align_of::<Backend>() == 1);
    assert!(size_of::<Intent>() == 1 && align_of::<Intent>() == 1);
    assert!(size_of::<Probe>() == 1 && align_of::<Probe>() == 1);
    assert!(size_of::<ProbeFail>() == 1 && align_of::<ProbeFail>() == 1);
    assert!(size_of::<Refusal>() == 1 && align_of::<Refusal>() == 1);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<ProfileId>() == 24 && align_of::<ProfileId>() == 8);
    assert!(size_of::<OpenRequest>() == 32 && align_of::<OpenRequest>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<ProfileId>() == 12 && align_of::<ProfileId>() == 4);
    assert!(size_of::<OpenRequest>() == 20 && align_of::<OpenRequest>() == 4);
};

#[cfg(target_arch = "wasm32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<store::WebStore>() == 88 && align_of::<store::WebStore>() == 8);
    assert!(size_of::<blob::WebBlobs<'_, ()>>() == 8 && align_of::<blob::WebBlobs<'_, ()>>() == 4);
};
