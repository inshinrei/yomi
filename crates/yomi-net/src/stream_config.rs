/// Clamped WebSocket/SSE knobs. Gap caps are crate constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamConfig {
    pub connect_timeout_ms: u32,
    pub heartbeat_interval_ms: u32,
    pub heartbeat_timeout_ms: u32,
    pub idle_timeout_ms: u32,
    pub backoff_base_ms: u32,
    pub backoff_max_ms: u32,
    pub sync_timeout_ms: u32,
    pub max_streams: u16,
}

impl StreamConfig {
    pub const DEFAULT: Self = Self {
        connect_timeout_ms: 10_000,
        heartbeat_interval_ms: 15_000,
        heartbeat_timeout_ms: 10_000,
        idle_timeout_ms: 45_000,
        backoff_base_ms: 1_000,
        backoff_max_ms: 30_000,
        sync_timeout_ms: 15_000,
        max_streams: 32,
    };

    /// Clamp every field into the documented range.
    pub(crate) fn clamped(self) -> Self {
        let backoff_base_ms = self.backoff_base_ms.clamp(1, 60_000);
        Self {
            connect_timeout_ms: self.connect_timeout_ms.clamp(1, 120_000),
            heartbeat_interval_ms: self.heartbeat_interval_ms.clamp(1, 120_000),
            heartbeat_timeout_ms: self.heartbeat_timeout_ms.clamp(1, 120_000),
            idle_timeout_ms: self.idle_timeout_ms.clamp(1, 300_000),
            backoff_base_ms,
            backoff_max_ms: self.backoff_max_ms.clamp(1, 60_000).max(backoff_base_ms),
            sync_timeout_ms: self.sync_timeout_ms.clamp(1, 120_000),
            max_streams: self.max_streams.clamp(1, 256),
        }
    }
}
