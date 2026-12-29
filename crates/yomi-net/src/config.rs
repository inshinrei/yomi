/// Clamped retry and capacity knobs. Defaults match the F-021 messenger schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryConfig {
    pub extra_tries: u8,
    pub base_delay_ms: u32,
    pub max_delay_ms: u32,
    pub health_trip: u8,
    pub timeout_ms: u32,
    pub wait_cap: u16,
    pub inflight_cap: u16,
}

impl RetryConfig {
    pub const DEFAULT: Self = Self {
        extra_tries: 3,
        base_delay_ms: 1_000,
        max_delay_ms: 8_000,
        health_trip: 5,
        timeout_ms: 30_000,
        wait_cap: 64,
        inflight_cap: 64,
    };

    /// Clamp every field into the documented range. `max_delay_ms` stays at least `base_delay_ms`.
    pub const fn clamped(self) -> Self {
        let extra_tries = clamp_u8(self.extra_tries, 0, 8);
        let base_delay_ms = clamp_u32(self.base_delay_ms, 1, 60_000);
        let max_raw = clamp_u32(self.max_delay_ms, 1, 60_000);
        let max_delay_ms = if max_raw < base_delay_ms {
            base_delay_ms
        } else {
            max_raw
        };
        Self {
            extra_tries,
            base_delay_ms,
            max_delay_ms,
            health_trip: clamp_u8(self.health_trip, 1, 32),
            timeout_ms: clamp_u32(self.timeout_ms, 1, 120_000),
            wait_cap: clamp_u16(self.wait_cap, 1, 256),
            inflight_cap: clamp_u16(self.inflight_cap, 1, 256),
        }
    }
}

const fn clamp_u8(value: u8, min: u8, max: u8) -> u8 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

const fn clamp_u16(value: u16, min: u16, max: u16) -> u16 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

const fn clamp_u32(value: u32, min: u32, max: u32) -> u32 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}
