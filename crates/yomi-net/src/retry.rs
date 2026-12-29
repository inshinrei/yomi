use crate::config::RetryConfig;
use crate::types::{HostOutcome, HostResult};

pub(crate) fn valid_status(status: u16) -> bool {
    (100..=599).contains(&status)
}

/// 5xx, 429, transport errors, and timeouts retry. Other HTTP statuses do not.
pub(crate) fn retryable_status(status: u16) -> bool {
    status == 429 || (500..600).contains(&status)
}

pub(crate) fn retryable_outcome(outcome: &HostOutcome) -> bool {
    match &outcome.result {
        HostResult::Http { status, .. } if !valid_status(*status) => true,
        HostResult::Http { status, .. } => retryable_status(*status),
        HostResult::Transport | HostResult::Timeout => true,
    }
}

/// `base * 2^retry_index`, capped, then minus a bounded jitter fraction of that delay.
pub(crate) fn retry_delay_ms(cfg: RetryConfig, retry_index: u8, jitter_u64: u64) -> u32 {
    let shift = u32::from(retry_index).min(16);
    let exp = cfg.base_delay_ms.saturating_mul(1u32 << shift);
    let capped = exp.min(cfg.max_delay_ms);
    let span = capped / 4;
    let jitter = (jitter_u64 % u64::from(span.saturating_add(1))) as u32;
    capped.saturating_sub(jitter)
}

pub(crate) fn success_status(status: u16) -> bool {
    (200..400).contains(&status)
}
