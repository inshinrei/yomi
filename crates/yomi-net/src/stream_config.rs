use crate::stream::GAP_FRAME_CAP;

/// Clamped WebSocket/SSE knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamConfig {
    pub connect_timeout_ms: u32,
    pub heartbeat_interval_ms: u32,
    pub heartbeat_timeout_ms: u32,
    pub idle_timeout_ms: u32,
    pub backoff_base_ms: u32,
    pub backoff_max_ms: u32,
    pub catch_timeout_ms: u32,
    pub catch_backoff_base_ms: u32,
    pub catch_backoff_max_ms: u32,
    pub max_streams: u16,
    pub gap_frames: u16,
    pub gap_bytes: u32,
}

impl StreamConfig {
    pub const DEFAULT: Self = Self {
        connect_timeout_ms: 10_000,
        heartbeat_interval_ms: 15_000,
        heartbeat_timeout_ms: 10_000,
        idle_timeout_ms: 45_000,
        backoff_base_ms: 1_000,
        backoff_max_ms: 30_000,
        catch_timeout_ms: 15_000,
        catch_backoff_base_ms: 1_000,
        catch_backoff_max_ms: 30_000,
        max_streams: 32,
        gap_frames: GAP_FRAME_CAP,
        gap_bytes: 256 * 1024,
    };

    /// Clamp every field into the documented range.
    pub(crate) fn clamped(self) -> Self {
        let backoff_base_ms = self.backoff_base_ms.clamp(1, 60_000);
        let catch_backoff_base_ms = self.catch_backoff_base_ms.clamp(1, 60_000);
        Self {
            connect_timeout_ms: self.connect_timeout_ms.clamp(1, 120_000),
            heartbeat_interval_ms: self.heartbeat_interval_ms.clamp(1, 120_000),
            heartbeat_timeout_ms: self.heartbeat_timeout_ms.clamp(1, 120_000),
            idle_timeout_ms: self.idle_timeout_ms.clamp(1, 300_000),
            backoff_base_ms,
            backoff_max_ms: self.backoff_max_ms.clamp(1, 60_000).max(backoff_base_ms),
            catch_timeout_ms: self.catch_timeout_ms.clamp(1, 120_000),
            catch_backoff_base_ms,
            catch_backoff_max_ms: self
                .catch_backoff_max_ms
                .clamp(1, 60_000)
                .max(catch_backoff_base_ms),
            max_streams: self.max_streams.clamp(1, 256),
            gap_frames: self.gap_frames.clamp(1, GAP_FRAME_CAP),
            gap_bytes: self.gap_bytes.clamp(1, 4 * 1024 * 1024),
        }
    }
}
