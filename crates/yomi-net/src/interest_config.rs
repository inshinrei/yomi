/// Clamped InterestSet caps. Kinds and TTLs stay app-declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterestConfig {
    pub max_kinds: u8,
    pub max_keys: u16,
    pub batch_keys: u8,
    pub timeout_ms: u32,
    pub backoff_base_ms: u32,
    pub backoff_max_ms: u32,
}

impl InterestConfig {
    pub const DEFAULT: Self = Self {
        max_kinds: 8,
        max_keys: 256,
        batch_keys: 32,
        timeout_ms: 30_000,
        backoff_base_ms: 1_000,
        backoff_max_ms: 8_000,
    };

    pub(crate) fn clamped(self) -> Self {
        let backoff_base_ms = self.backoff_base_ms.clamp(1, 60_000);
        Self {
            max_kinds: self.max_kinds.clamp(1, 32),
            max_keys: self.max_keys.clamp(1, 1_024),
            batch_keys: self.batch_keys.clamp(1, 64),
            timeout_ms: self.timeout_ms.clamp(1, 120_000),
            backoff_base_ms,
            backoff_max_ms: self.backoff_max_ms.clamp(1, 60_000).max(backoff_base_ms),
        }
    }
}
