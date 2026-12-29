use crate::config::RetryConfig;
use crate::types::HostOutcome;

/// 5xx, 429, transport errors, and timeouts retry. Other HTTP statuses do not.
pub fn retryable_status(status: u16) -> bool {
    status == 429 || (500..600).contains(&status)
}

pub(crate) fn retryable_outcome(outcome: &HostOutcome) -> bool {
    match outcome {
        HostOutcome::Http { status, .. } => retryable_status(*status),
        HostOutcome::Transport { .. } | HostOutcome::Timeout { .. } => true,
    }
}

/// `base * 2^retry_index`, capped, then minus caller jitter. Result stays in `0..=capped`.
pub fn retry_delay_ms(cfg: RetryConfig, retry_index: u8, jitter_ms: u32) -> u32 {
    let shift = u32::from(retry_index).min(16);
    let exp = cfg.base_delay_ms.saturating_mul(1u32 << shift);
    let capped = exp.min(cfg.max_delay_ms);
    capped.saturating_sub(jitter_ms.min(capped))
}

pub(crate) fn success_status(status: u16) -> bool {
    (200..400).contains(&status)
}
