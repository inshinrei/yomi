#![forbid(unsafe_code)]

mod choice;

#[cfg(target_arch = "wasm32")]
mod open_db;
#[cfg(target_arch = "wasm32")]
mod probe;
#[cfg(target_arch = "wasm32")]
mod sql;
#[cfg(target_arch = "wasm32")]
mod store;

pub use choice::{Backend, Intent, OpenRequest, Probe, ProbeFail, ProfileId, Refusal, select};

#[cfg(target_arch = "wasm32")]
pub use store::WebStore;

#[cfg(test)]
mod tests_choice;

const _: () = assert!(yomi_storage::ID_TEXT_MAX_BYTES == yomi_id::REMOTE_TEXT_MAX_BYTES);
