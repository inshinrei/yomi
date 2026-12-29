use crate::OutboxConfig;

/// Cap applied to an HTTP 429 `Retry-After` delay.
pub const RETRY_AFTER_CAP_MS: u64 = 24 * 60 * 60 * 1_000;

/// `1s * 2^(attempts-1)`, capped, then plus injected jitter in `0..=capped`.
pub fn retry_delay_ms(cfg: OutboxConfig, attempts: u8, jitter_u64: u64) -> u64 {
    let shift = u32::from(attempts.saturating_sub(1)).min(16);
    let exp = cfg.base_backoff_ms.saturating_mul(1u64 << shift);
    let capped = exp.min(cfg.max_backoff_ms);
    let span = capped.saturating_add(1);
    capped.saturating_add(jitter_u64 % span)
}

pub fn retry_after_ms(retry_after_ms: u64) -> u64 {
    retry_after_ms.min(RETRY_AFTER_CAP_MS)
}

pub fn failure_delay_ms(
    cfg: OutboxConfig,
    attempts: u8,
    retry_after_ms: Option<u64>,
    jitter_u64: u64,
) -> u64 {
    let backoff = retry_delay_ms(cfg, attempts, jitter_u64);
    match retry_after_ms {
        Some(after) => backoff.max(self::retry_after_ms(after)),
        None => backoff,
    }
}
