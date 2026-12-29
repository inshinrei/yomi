use crate::types::{ApiError, ApiErrorKind};

/// Hard cap from `performance.md` §6. Overflow overwrites the oldest slot.
pub const API_ERRORS_CAP: usize = 50;

/// Fixed 50-entry error mirror. Init fills the array once; later pushes allocate nothing.
#[derive(Clone, Debug)]
pub struct ApiErrorsRing {
    slots: [ApiError; API_ERRORS_CAP],
    head: u8,
    len: u8,
}

const EMPTY: ApiError = ApiError {
    req_id: 0,
    at_ms: 0,
    status: 0,
    kind: ApiErrorKind::Http,
};

impl ApiErrorsRing {
    pub const fn new() -> Self {
        Self {
            slots: [EMPTY; API_ERRORS_CAP],
            head: 0,
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Overwrite the next slot. After init this is index arithmetic only.
    pub fn push(&mut self, error: ApiError) {
        let index = usize::from(self.head);
        self.slots[index] = error;
        self.head = self.head.wrapping_add(1);
        if usize::from(self.head) == API_ERRORS_CAP {
            self.head = 0;
        }
        if usize::from(self.len) < API_ERRORS_CAP {
            self.len = self.len.saturating_add(1);
        }
    }

    /// Oldest entry first.
    pub fn get(&self, index: usize) -> Option<ApiError> {
        if index >= usize::from(self.len) {
            return None;
        }
        let start = if usize::from(self.len) < API_ERRORS_CAP {
            0
        } else {
            usize::from(self.head)
        };
        let slot = (start + index) % API_ERRORS_CAP;
        Some(self.slots[slot])
    }
}

impl Default for ApiErrorsRing {
    fn default() -> Self {
        Self::new()
    }
}
