mod blob;
mod cipher;
mod open;
mod preflight;
mod sql;
mod store;
mod version;

pub use blob::NativeBlobStore;
pub use store::NativeStore;

const _: () = assert!(yomi_storage::ID_TEXT_MAX_BYTES == yomi_id::REMOTE_TEXT_MAX_BYTES);

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<NativeStore>() == 112);
    assert!(align_of::<NativeStore>() == 8);
};

#[cfg(test)]
mod tests_open;

#[cfg(test)]
mod tests_tx;

#[cfg(test)]
mod tests_recover;

#[cfg(test)]
mod tests_quiesce;

#[cfg(test)]
mod tests_blob;

#[cfg(test)]
mod tests_cipher;
