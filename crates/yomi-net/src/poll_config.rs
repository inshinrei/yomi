/// Clamped long-poll knobs. Defaults match the F-022 messenger schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollConfig {
    pub poll_time_ms: u32,
    pub hold_slack_ms: u32,
    pub min_fetch_timeout_ms: u32,
    pub backoff_base_ms: u32,
    pub backoff_max_ms: u32,
    pub delay_max_ms: u32,
    pub hold_max_ms: u32,
    pub url_max_bytes: u16,
    pub batch_items: u16,
    pub batch_bytes: u32,
    pub batch_window_ms: u16,
}

impl PollConfig {
    pub const DEFAULT: Self = Self {
        poll_time_ms: 30_000,
        hold_slack_ms: 15_000,
        min_fetch_timeout_ms: 1_000,
        backoff_base_ms: 1_000,
        backoff_max_ms: 30_000,
        delay_max_ms: 30_000,
        hold_max_ms: 600_000,
        url_max_bytes: 2_048,
        batch_items: 500,
        batch_bytes: 256 * 1024,
        batch_window_ms: 16,
    };

    /// Clamp every field into the documented range.
    pub(crate) fn clamped(self) -> Self {
        let poll_time_ms = self.poll_time_ms.clamp(1, 120_000);
        let hold_slack_ms = self.hold_slack_ms.clamp(0, 60_000);
        let min_fetch_timeout_ms = self.min_fetch_timeout_ms.clamp(1, 120_000);
        let backoff_base_ms = self.backoff_base_ms.clamp(1, 60_000);
        let backoff_max_ms = self.backoff_max_ms.clamp(1, 60_000).max(backoff_base_ms);
        let delay_max_ms = self.delay_max_ms.clamp(0, 120_000);
        let hold_floor = poll_time_ms.saturating_add(hold_slack_ms);
        Self {
            poll_time_ms,
            hold_slack_ms,
            min_fetch_timeout_ms,
            backoff_base_ms,
            backoff_max_ms,
            delay_max_ms,
            hold_max_ms: self.hold_max_ms.clamp(hold_floor, 600_000),
            url_max_bytes: self.url_max_bytes.clamp(1, 2_048),
            batch_items: self.batch_items.clamp(1, 500),
            batch_bytes: self.batch_bytes.clamp(1, 256 * 1024),
            batch_window_ms: self.batch_window_ms.clamp(0, 1_000),
        }
    }

    /// `max(fetchTimeout >= 1000, pollTimeMs) + 15s`, then the hold cap.
    /// This hold may exceed [`crate::RetryConfig`] 120s per-call clamp.
    pub fn hold_timeout_ms(self, fetch_timeout_ms: u32) -> u32 {
        let fetch = if fetch_timeout_ms >= self.min_fetch_timeout_ms {
            fetch_timeout_ms
        } else {
            self.poll_time_ms
        };
        fetch
            .max(self.poll_time_ms)
            .saturating_add(self.hold_slack_ms)
            .min(self.hold_max_ms)
    }

    pub fn clamp_delay_ms(self, delay_ms: u32) -> u32 {
        delay_ms.min(self.delay_max_ms)
    }
}
