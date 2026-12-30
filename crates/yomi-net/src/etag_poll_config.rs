/// Clamped adaptive-poll knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EtagPollConfig {
    pub max_specs: u8,
    pub etag_max_bytes: u8,
    pub stretch_shift: u8,
    pub interval_max_ms: u32,
    pub timeout_ms: u32,
    pub backoff_base_ms: u32,
    pub backoff_max_ms: u32,
}

impl EtagPollConfig {
    pub const DEFAULT: Self = Self {
        max_specs: 16,
        etag_max_bytes: 128,
        stretch_shift: 3,
        interval_max_ms: 300_000,
        timeout_ms: 30_000,
        backoff_base_ms: 1_000,
        backoff_max_ms: 8_000,
    };

    pub(crate) fn clamped(self) -> Self {
        let backoff_base_ms = self.backoff_base_ms.clamp(1, 60_000);
        Self {
            max_specs: self.max_specs.clamp(1, 64),
            etag_max_bytes: self.etag_max_bytes.clamp(1, 128),
            stretch_shift: self.stretch_shift.clamp(0, 6),
            interval_max_ms: self.interval_max_ms.clamp(1, 3_600_000),
            timeout_ms: self.timeout_ms.clamp(1, 120_000),
            backoff_base_ms,
            backoff_max_ms: self.backoff_max_ms.clamp(1, 60_000).max(backoff_base_ms),
        }
    }
}
