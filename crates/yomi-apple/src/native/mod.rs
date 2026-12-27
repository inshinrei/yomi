mod open;
mod sql;
mod store;

pub use store::NativeStore;

const _: () = assert!(yomi_storage::ID_TEXT_MAX_BYTES == yomi_id::REMOTE_TEXT_MAX_BYTES);

#[cfg(test)]
mod tests_open;

#[cfg(test)]
mod tests_tx;
