#![forbid(unsafe_code)]
#![no_std]

//! Pure HTTP, long-poll, and WebSocket/SSE `NetPort` machines.
//!
//! `yomi-core` emits `Effect::Net` with opaque request bytes. The L2 caller
//! encodes those bytes through the codec edge, then [`NetMachine::submit`]s an
//! [`HttpCall`] that carries wire bytes only. This crate emits [`HttpRequestEffect`]
//! for the L4 host, which attaches credentials at send time. A terminal
//! [`NetFinish`] body is decoded through `EdgeSession::decode` before core sees
//! `Event::NetResult`. Core never receives the raw wire body from this crate.
//! [`StreamMachine`] takes already-parsed `(stream, seq, bytes)` frames.

extern crate alloc;

mod config;
mod machine;
mod poll;
mod poll_config;
mod poll_machine;
mod poll_url;
mod retry;
mod ring;
mod stream;
mod stream_catch;
mod stream_config;
mod stream_gap;
mod stream_machine;
mod types;

pub use config::RetryConfig;
pub use machine::NetMachine;
pub use poll::{PollBatch, PollError, PollOut, PollSplit};
pub use poll_config::PollConfig;
pub use poll_machine::LongPollMachine;
pub use ring::{API_ERRORS_CAP, ApiErrorsRing};
pub use stream::{
    GAP_BYTE_CAP, GAP_FRAME_CAP, StreamCmd, StreamError, StreamFrame, StreamKey, StreamKind,
    StreamOut, StreamSync,
};
pub use stream_config::StreamConfig;
pub use stream_machine::StreamMachine;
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
mod tests_poll_cursor;
#[cfg(test)]
mod tests_poll_pause;
#[cfg(test)]
mod tests_retry;
#[cfg(test)]
mod tests_ring;
#[cfg(test)]
mod tests_stream;
#[cfg(test)]
mod tests_stream_gap;
#[cfg(test)]
mod tests_stream_pause;
#[cfg(test)]
mod tests_stream_review;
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
    assert!(size_of::<PollConfig>() == 28 && align_of::<PollConfig>() == 4);
    assert!(size_of::<PollError>() == 1 && align_of::<PollError>() == 1);
    assert!(size_of::<StreamKey>() == 4 && align_of::<StreamKey>() == 4);
    assert!(size_of::<StreamKind>() == 1 && align_of::<StreamKind>() == 1);
    assert!(size_of::<StreamError>() == 1 && align_of::<StreamError>() == 1);
    assert!(size_of::<StreamConfig>() == 32 && align_of::<StreamConfig>() == 4);
    assert!(size_of::<StreamSync>() == 32 && align_of::<StreamSync>() == 8);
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
    assert!(size_of::<PollSplit>() == 56 && align_of::<PollSplit>() == 8);
    assert!(size_of::<PollOut>() == 48 && align_of::<PollOut>() == 8);
    assert!(size_of::<LongPollMachine>() == 368 && align_of::<LongPollMachine>() == 8);
    assert!(size_of::<PollBatch<'_>>() == 32 && align_of::<PollBatch<'_>>() == 8);
    assert!(size_of::<StreamCmd>() == 40 && align_of::<StreamCmd>() == 8);
    assert!(size_of::<StreamFrame>() == 40 && align_of::<StreamFrame>() == 8);
    assert!(size_of::<StreamOut>() == 72 && align_of::<StreamOut>() == 8);
    assert!(size_of::<StreamMachine>() == 136 && align_of::<StreamMachine>() == 8);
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
    assert!(size_of::<PollSplit>() == 32 && align_of::<PollSplit>() == 4);
    assert!(size_of::<PollOut>() == 24 && align_of::<PollOut>() == 4);
    assert!(size_of::<LongPollMachine>() == 240 && align_of::<LongPollMachine>() == 8);
    assert!(size_of::<PollBatch<'_>>() == 16 && align_of::<PollBatch<'_>>() == 4);
    assert!(size_of::<StreamCmd>() == 24 && align_of::<StreamCmd>() == 4);
    assert!(size_of::<StreamFrame>() == 24 && align_of::<StreamFrame>() == 8);
    assert!(size_of::<StreamOut>() == 36 && align_of::<StreamOut>() == 4);
    assert!(size_of::<StreamMachine>() == 104 && align_of::<StreamMachine>() == 8);
};
