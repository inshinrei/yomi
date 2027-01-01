use core::mem::size_of;

use yomi_id::EntityKey;

pub(crate) const ENTRY_OVERHEAD: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedRow {
    payload: Vec<u8>,
    rev: u64,
}

impl CachedRow {
    pub fn from_vec(payload: Vec<u8>) -> Self {
        Self { payload, rev: 0 }
    }

    pub fn from_slice(payload: &[u8]) -> Self {
        Self {
            payload: payload.to_vec(),
            rev: 0,
        }
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub(crate) fn set_rev(&mut self, rev: u64) {
        self.rev = rev;
    }

    pub fn estimated_bytes(&self) -> usize {
        size_of::<EntityKey>()
            .saturating_add(size_of::<Self>())
            .saturating_add(self.payload.capacity())
            .saturating_add(size_of::<u64>())
            .saturating_add(ENTRY_OVERHEAD)
    }
}

const _: () = {
    assert!(core::mem::align_of::<CachedRow>() == 8);
};
