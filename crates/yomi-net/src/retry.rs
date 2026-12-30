use alloc::vec::Vec;

use crate::config::RetryConfig;
use crate::types::{ApiErrorKind, FinishKind, HostResult};

pub(crate) enum Class {
    Success {
        status: u16,
        body: Vec<u8>,
    },
    Permanent {
        status: u16,
        body: Vec<u8>,
    },
    Retryable {
        status: u16,
        kind: ApiErrorKind,
        body: Vec<u8>,
    },
}

pub(crate) fn finish_kind(kind: ApiErrorKind) -> FinishKind {
    match kind {
        ApiErrorKind::Http => FinishKind::Http,
        ApiErrorKind::Transport => FinishKind::Transport,
        ApiErrorKind::Timeout => FinishKind::Timeout,
    }
}

pub(crate) fn classify(
    result: HostResult,
    conditional: bool,
) -> (Class, Option<compact_str::CompactString>) {
    match result {
        HostResult::Timeout => (
            Class::Retryable {
                status: 0,
                kind: ApiErrorKind::Timeout,
                body: Vec::new(),
            },
            None,
        ),
        HostResult::Transport => (
            Class::Retryable {
                status: 0,
                kind: ApiErrorKind::Transport,
                body: Vec::new(),
            },
            None,
        ),
        HostResult::Http { status, etag, .. } if !(100..=599).contains(&status) => (
            Class::Retryable {
                status: 0,
                kind: ApiErrorKind::Transport,
                body: Vec::new(),
            },
            etag,
        ),
        HostResult::Http { status, body, etag }
            if status == 429 || (500..600).contains(&status) =>
        {
            (
                Class::Retryable {
                    status,
                    kind: ApiErrorKind::Http,
                    body,
                },
                etag,
            )
        }
        HostResult::Http {
            status: 304,
            body,
            etag,
        } if conditional => (Class::Success { status: 304, body }, etag),
        HostResult::Http {
            status: 304,
            body,
            etag,
        } => (Class::Permanent { status: 304, body }, etag),
        HostResult::Http { status, body, etag } if (200..400).contains(&status) => {
            (Class::Success { status, body }, etag)
        }
        HostResult::Http { status, body, etag } => (Class::Permanent { status, body }, etag),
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
