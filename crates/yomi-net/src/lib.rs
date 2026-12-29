#![forbid(unsafe_code)]
#![no_std]

//! Pure HTTP `NetPort` machine.
//!
//! `yomi-core` emits `Effect::Net` with opaque request bytes. The L2 caller
//! encodes those bytes through the codec edge, then [`NetMachine::submit`]s an
//! [`HttpCall`] that carries wire bytes only. This crate emits [`HttpRequestEffect`]
//! for the L4 host, which attaches credentials at send time. A terminal
//! [`NetFinish`] body is decoded through `EdgeSession::decode` before core sees
//! `Event::NetResult`. Core never receives the raw wire body from this crate.

extern crate alloc;

mod config;
mod machine;
mod poll;
mod poll_config;
mod poll_url;
mod retry;
mod ring;
mod types;

pub use config::RetryConfig;
pub use machine::NetMachine;
pub use poll::{LongPollMachine, PollError, PollEvent, PollFlush, PollIngest, PollOut, PollSplit};
pub use poll_config::PollConfig;
pub use poll_url::poll_url_ok;
pub use ring::{API_ERRORS_CAP, ApiErrorsRing};
pub use types::{
    ApiError, ApiErrorKind, ApiHealth, FinishKind, HostOutcome, HostResult, HttpCall, HttpMethod,
    HttpRequestEffect, NetAbort, NetError, NetFinish, NetOut, RequestBody, RequestScope,
    RetryLimit, Target,
};

#[cfg(test)]
mod tests_gate;
#[cfg(test)]
mod tests_policy;
#[cfg(test)]
mod tests_poll;
#[cfg(test)]
mod tests_poll_pause;
#[cfg(test)]
mod tests_retry;
#[cfg(test)]
mod tests_ring;
#[cfg(test)]
mod tests_support;

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<HttpMethod>() == 1 && align_of::<HttpMethod>() == 1);
    assert!(size_of::<RetryLimit>() == 2 && align_of::<RetryLimit>() == 1);
    assert!(size_of::<RequestScope>() == 1 && align_of::<RequestScope>() == 1);
    assert!(size_of::<FinishKind>() == 1 && align_of::<FinishKind>() == 1);
    assert!(size_of::<ApiHealth>() == 1 && align_of::<ApiHealth>() == 1);
    assert!(size_of::<ApiErrorKind>() == 1 && align_of::<ApiErrorKind>() == 1);
    assert!(size_of::<NetError>() == 1 && align_of::<NetError>() == 1);
    assert!(size_of::<ApiError>() == 24 && align_of::<ApiError>() == 8);
    assert!(size_of::<RetryConfig>() == 16 && align_of::<RetryConfig>() == 4);
    assert!(size_of::<ApiErrorsRing>() == 1208 && align_of::<ApiErrorsRing>() == 8);
    assert!(size_of::<RequestBody>() == 32 && align_of::<RequestBody>() == 8);
    assert!(size_of::<NetAbort>() == 16 && align_of::<NetAbort>() == 8);
    assert!(size_of::<PollConfig>() == 40 && align_of::<PollConfig>() == 4);
    assert!(size_of::<PollError>() == 1 && align_of::<PollError>() == 1);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<Target>() == 32 && align_of::<Target>() == 8);
    assert!(size_of::<HttpCall>() == 384 && align_of::<HttpCall>() == 8);
    assert!(size_of::<HttpRequestEffect>() == 384 && align_of::<HttpRequestEffect>() == 8);
    assert!(size_of::<HostOutcome>() == 48 && align_of::<HostOutcome>() == 8);
    assert!(size_of::<HostResult>() == 32 && align_of::<HostResult>() == 8);
    assert!(size_of::<NetFinish>() == 40 && align_of::<NetFinish>() == 8);
    assert!(size_of::<NetOut>() == 72 && align_of::<NetOut>() == 8);
    assert!(size_of::<NetMachine>() == 1288 && align_of::<NetMachine>() == 8);
    assert!(size_of::<PollConfig>() == 40 && align_of::<PollConfig>() == 4);
    assert!(size_of::<PollEvent>() == 24 && align_of::<PollEvent>() == 8);
    assert!(size_of::<PollSplit>() == 56 && align_of::<PollSplit>() == 8);
    assert!(size_of::<PollOut>() == 48 && align_of::<PollOut>() == 8);
    assert!(size_of::<PollError>() == 1 && align_of::<PollError>() == 1);
    assert!(size_of::<PollIngest>() == 32 && align_of::<PollIngest>() == 8);
    assert!(size_of::<PollFlush>() == 48 && align_of::<PollFlush>() == 8);
    assert!(size_of::<LongPollMachine>() == 344 && align_of::<LongPollMachine>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<Target>() == 16 && align_of::<Target>() == 4);
    assert!(size_of::<HttpCall>() == 216 && align_of::<HttpCall>() == 8);
    assert!(size_of::<HttpRequestEffect>() == 216 && align_of::<HttpRequestEffect>() == 8);
    assert!(size_of::<HostOutcome>() == 32 && align_of::<HostOutcome>() == 8);
    assert!(size_of::<HostResult>() == 16 && align_of::<HostResult>() == 4);
    assert!(size_of::<NetFinish>() == 24 && align_of::<NetFinish>() == 8);
    assert!(size_of::<NetOut>() == 36 && align_of::<NetOut>() == 4);
    assert!(size_of::<NetMachine>() == 1264 && align_of::<NetMachine>() == 8);
    assert!(size_of::<PollConfig>() == 40 && align_of::<PollConfig>() == 4);
    assert!(size_of::<PollEvent>() == 12 && align_of::<PollEvent>() == 4);
    assert!(size_of::<PollSplit>() == 32 && align_of::<PollSplit>() == 4);
    assert!(size_of::<PollOut>() == 24 && align_of::<PollOut>() == 4);
    assert!(size_of::<PollError>() == 1 && align_of::<PollError>() == 1);
    assert!(size_of::<PollIngest>() == 16 && align_of::<PollIngest>() == 4);
    assert!(size_of::<PollFlush>() == 24 && align_of::<PollFlush>() == 4);
    assert!(size_of::<LongPollMachine>() == 240 && align_of::<LongPollMachine>() == 8);
};
