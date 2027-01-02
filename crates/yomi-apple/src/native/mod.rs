mod blob;
mod cipher;
mod open;
mod outbox;
mod preflight;
mod rows;
mod rows_page;
mod sql;
mod sql_ack;
mod sql_poll;
mod sql_rewrite;
mod sql_tx;
mod sql_upload;
mod store;
mod version;

pub use blob::NativeBlobs;
pub use store::NativeStore;

const _: () = assert!(yomi_storage::ID_TEXT_MAX_BYTES == yomi_id::REMOTE_TEXT_MAX_BYTES);

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<NativeStore>() == 120);
    assert!(align_of::<NativeStore>() == 8);
    assert!(size_of::<NativeBlobs<'_, ()>>() == 16);
    assert!(align_of::<NativeBlobs<'_, ()>>() == 8);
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
mod tests_blob_review;

#[cfg(test)]
mod tests_cipher;

#[cfg(test)]
mod tests_outbox;

#[cfg(test)]
mod tests_outbox_wait;

#[cfg(test)]
mod tests_outbox_ack;

#[cfg(test)]
mod tests_upload;

#[cfg(test)]
mod tests_parent;

#[cfg(test)]
mod tests_rank;

#[cfg(test)]
mod tests_page;
