#![forbid(unsafe_code)]

//! Pure HTTP `NetPort` machine.
//!
//! `yomi-core` emits `Effect::Net(NetEffect { req_id, body })` and later consumes
//! `Event::NetResult`. Core never names HTTP. This crate is the only interpreter:
//! the L2 caller supplies method, URL, headers, timeout, scope, and fencing tokens,
//! `NetMachine` emits `HttpRequestEffect` for the L4 host, and a terminal
//! `NetFinish` becomes `Event::NetResult` through [`finish_event`]. The host
//! executes `HttpRequestEffect` and attaches credentials at send time.

mod config;
mod core_bridge;
mod machine;
mod retry;
mod ring;
mod types;

pub use config::RetryConfig;
pub use core_bridge::{decode_finish_prefix, finish_event};
pub use machine::NetMachine;
pub use retry::{retry_delay_ms, retryable_status};
pub use ring::{API_ERRORS_CAP, ApiErrorsRing};
pub use types::{
    ApiError, ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HttpCall, HttpMethod,
    HttpRequestEffect, HttpRoute, NetError, NetFinish, NetOut, RequestBody, RequestScope,
};

#[cfg(test)]
mod tests_gate;
#[cfg(test)]
mod tests_retry;
#[cfg(test)]
mod tests_ring;
#[cfg(test)]
mod tests_support;

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<HttpMethod>() == 1 && align_of::<HttpMethod>() == 1);
    assert!(size_of::<RequestScope>() == 1 && align_of::<RequestScope>() == 1);
    assert!(size_of::<FinishKind>() == 1 && align_of::<FinishKind>() == 1);
    assert!(size_of::<ApiHealth>() == 1 && align_of::<ApiHealth>() == 1);
    assert!(size_of::<ApiErrorKind>() == 1 && align_of::<ApiErrorKind>() == 1);
    assert!(size_of::<NetError>() == 1 && align_of::<NetError>() == 1);
    assert!(size_of::<ApiError>() == 24 && align_of::<ApiError>() == 8);
    assert!(size_of::<RetryConfig>() == 20 && align_of::<RetryConfig>() == 4);
    assert!(size_of::<ApiErrorsRing>() == 1208 && align_of::<ApiErrorsRing>() == 8);
    assert!(size_of::<RequestBody>() == 32 && align_of::<RequestBody>() == 8);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<HttpRoute>() == 344 && align_of::<HttpRoute>() == 8);
    assert!(size_of::<HttpCall>() == 384 && align_of::<HttpCall>() == 8);
    assert!(size_of::<HttpRequestEffect>() == 384 && align_of::<HttpRequestEffect>() == 8);
    assert!(size_of::<HostOutcome>() == 48 && align_of::<HostOutcome>() == 8);
    assert!(size_of::<NetFinish>() == 40 && align_of::<NetFinish>() == 8);
    assert!(size_of::<NetOut>() == 40 && align_of::<NetOut>() == 8);
    assert!(size_of::<NetMachine>() == 1320 && align_of::<NetMachine>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<HttpRoute>() == 176 && align_of::<HttpRoute>() == 4);
    assert!(size_of::<HttpCall>() == 216 && align_of::<HttpCall>() == 8);
    assert!(size_of::<HttpRequestEffect>() == 224 && align_of::<HttpRequestEffect>() == 8);
    assert!(size_of::<HostOutcome>() == 32 && align_of::<HostOutcome>() == 8);
    assert!(size_of::<NetFinish>() == 24 && align_of::<NetFinish>() == 8);
    assert!(size_of::<NetOut>() == 24 && align_of::<NetOut>() == 8);
    assert!(size_of::<NetMachine>() == 1280 && align_of::<NetMachine>() == 8);
};
