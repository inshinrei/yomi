use alloc::vec::Vec;

use yomi_prim::TokenBucket;

use crate::types::{EndpointId, NetError};

pub(crate) struct Rates {
    slots: Vec<(EndpointId, TokenBucket)>,
    max: u8,
    retry_after_max_ms: u32,
}

impl Rates {
    pub(crate) fn new(max: u8, retry_after_max_ms: u32) -> Self {
        Self {
            slots: Vec::new(),
            max,
            retry_after_max_ms,
        }
    }

    pub(crate) fn declare(
        &mut self,
        id: EndpointId,
        capacity: u32,
        refill_per_sec: u32,
        now_ms: u64,
    ) -> Result<(), NetError> {
        if capacity == 0 {
            return Err(NetError::Rate);
        }
        if self.slots.iter().any(|(held, _)| *held == id) {
            return Err(NetError::Duplicate);
        }
        if self.slots.len() >= usize::from(self.max) {
            return Err(NetError::Full);
        }
        self.slots
            .push((id, TokenBucket::new(capacity, refill_per_sec, now_ms)));
        Ok(())
    }

    pub(crate) fn known(&self, id: EndpointId) -> bool {
        self.slots.iter().any(|(held, _)| *held == id)
    }

    pub(crate) fn try_take(&mut self, id: EndpointId, now_ms: u64) -> Result<(), u64> {
        let Some((_, bucket)) = self.slots.iter_mut().find(|(held, _)| *held == id) else {
            return Ok(());
        };
        bucket.try_take(1, now_ms)
    }

    pub(crate) fn apply_retry_after(&mut self, id: EndpointId, retry_after_ms: u32, now_ms: u64) {
        let clamped = u64::from(retry_after_ms.min(self.retry_after_max_ms));
        if let Some((_, bucket)) = self.slots.iter_mut().find(|(held, _)| *held == id) {
            bucket.apply_retry_after(clamped, now_ms);
        }
    }

    pub(crate) fn clamp_retry_after(&self, retry_after_ms: u32) -> u64 {
        u64::from(retry_after_ms.min(self.retry_after_max_ms))
    }
}
