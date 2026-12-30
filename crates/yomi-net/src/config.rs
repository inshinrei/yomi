/// Clamped retry and capacity knobs. Defaults match the F-021 messenger schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryConfig {
    pub extra_tries: u8,
    pub base_delay_ms: u32,
    pub max_delay_ms: u32,
    pub health_trip: u8,
    pub timeout_ms: u32,
    pub hold_cap: u16,
}

impl RetryConfig {
    pub const DEFAULT: Self = Self {
        extra_tries: 3,
        base_delay_ms: 1_000,
        max_delay_ms: 8_000,
        health_trip: 5,
        timeout_ms: 30_000,
        hold_cap: 64,
    };

    /// Clamp every field into the documented range. `max_delay_ms` stays at least `base_delay_ms`.
    pub(crate) fn clamped(self) -> Self {
        let extra_tries = self.extra_tries.clamp(0, 8);
        let base_delay_ms = self.base_delay_ms.clamp(1, 60_000);
        let max_delay_ms = self.max_delay_ms.clamp(1, 60_000).max(base_delay_ms);
        Self {
            extra_tries,
            base_delay_ms,
            max_delay_ms,
            health_trip: self.health_trip.clamp(1, 32),
            timeout_ms: self.timeout_ms.clamp(1, 120_000),
            hold_cap: self.hold_cap.clamp(1, 256),
        }
    }
}

pub(crate) const ENDPOINT_CAP: u8 = 32;
pub(crate) const RETRY_AFTER_MAX_MS: u32 = 60_000;
