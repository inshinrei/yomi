use core::mem::size_of;

use yomi_id::EntityKey;

pub(crate) const ENTRY_OVERHEAD: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedRow {
    payload: Vec<u8>,
}

impl CachedRow {
    pub fn from_vec(payload: Vec<u8>) -> Self {
        Self { payload }
    }

    pub fn from_slice(payload: &[u8]) -> Self {
        Self {
            payload: payload.to_vec(),
        }
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn estimated_bytes(&self) -> usize {
        size_of::<EntityKey>()
            .saturating_add(size_of::<Self>())
            .saturating_add(self.payload.capacity())
            .saturating_add(ENTRY_OVERHEAD)
    }
}

const _: () = {
    assert!(size_of::<CachedRow>() == size_of::<Vec<u8>>());
    assert!(core::mem::align_of::<CachedRow>() == core::mem::align_of::<Vec<u8>>());
};
