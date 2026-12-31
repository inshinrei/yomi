#![forbid(unsafe_code)]
#![no_std]

//! Pure HTTP, long-poll, WebSocket/SSE, InterestSet, and ETag poll machines.
//!
//! `yomi-core` emits `Effect::Net` with opaque request bytes. The L2 caller
//! encodes those bytes through the codec edge, then [`NetMachine::submit`]s an
//! [`HttpCall`] that carries wire bytes only. This crate emits [`HttpRequestEffect`]
//! for the L4 host, which attaches credentials at send time. A terminal
//! [`NetFinish`] body is decoded through `EdgeSession::decode` before core sees
//! `Event::NetResult`. Core never receives the raw wire body from this crate.
//! [`StreamMachine`] takes already-parsed `(stream, seq, bytes)` frames.
//! [`InterestSet`] emits `(kind, keys)` batches for the codec edge.
//! [`EtagPoller`] submits adaptive polls through [`NetMachine`]. A 304 skips decode.
//! [`NetMachine`] dedupes opt-in flights, rate-limits declared endpoints,
//! and single-flights classified auth recovery without signing out.

extern crate alloc;

mod config;
mod etag_poll;
mod flow;
mod hold;
mod interest;
mod machine;
mod machine_submit;
mod poll;
mod poll_config;
mod poll_machine;
mod poll_url;
mod rate;
mod recover;
mod retry;
mod ring;
mod stream;
mod stream_catch;
mod stream_config;
mod stream_gap;
mod stream_machine;
mod types;
mod upload;
mod upload_http;
mod upload_net;
mod upload_queue;
mod upload_url;

pub use config::RetryConfig;
pub use etag_poll::{
    ETAG_MAX_BYTES, EtagPollConfig, EtagPollError, EtagPoller, PollSpec, REQ_ID_WINDOW,
};
pub use interest::{
    InterestBatch, InterestConfig, InterestError, InterestOut, InterestSet, InterestTtl,
};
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
    ApiError, ApiErrorKind, ApiHealth, AuthClass, AuthRecover, EndpointId, FinishKind, FlightKey,
    HostOutcome, HostResult, HttpCall, HttpMethod, HttpRequestEffect, NetAbort, NetError,
    NetFinish, NetOut, RecoverKind, RecoverResult, RequestBody, RequestScope, RetryLimit, Target,
    UploadAck,
};
pub use upload::{UPLOAD_REQ_BASE, UploadConfig, UploadEnd, UploadError, UploadFinish, UploadSpec};
pub use upload_queue::UploadQueue;

#[cfg(test)]
mod tests_auth;
#[cfg(test)]
mod tests_auth_burst;
#[cfg(test)]
mod tests_dedupe;
#[cfg(test)]
mod tests_etag;
#[cfg(test)]
mod tests_gate;
#[cfg(test)]
mod tests_interest;
#[cfg(test)]
mod tests_policy;
#[cfg(test)]
mod tests_poll;
#[cfg(test)]
mod tests_poll_cursor;
#[cfg(test)]
mod tests_poll_pause;
#[cfg(test)]
mod tests_rate;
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
#[cfg(test)]
mod tests_upload;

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
    assert!(size_of::<InterestError>() == 1 && align_of::<InterestError>() == 1);
    assert!(size_of::<EtagPollError>() == 1 && align_of::<EtagPollError>() == 1);
    assert!(size_of::<InterestConfig>() == 16 && align_of::<InterestConfig>() == 4);
    assert!(size_of::<InterestTtl>() == 8 && align_of::<InterestTtl>() == 4);
    assert!(size_of::<EtagPollConfig>() == 12 && align_of::<EtagPollConfig>() == 4);
    assert!(size_of::<FlightKey>() == 8 && align_of::<FlightKey>() == 8);
    assert!(size_of::<EndpointId>() == 2 && align_of::<EndpointId>() == 2);
    assert!(size_of::<AuthClass>() == 1 && align_of::<AuthClass>() == 1);
    assert!(size_of::<RecoverKind>() == 1 && align_of::<RecoverKind>() == 1);
    assert!(size_of::<AuthRecover>() == 16 && align_of::<AuthRecover>() == 8);
    assert!(size_of::<RecoverResult>() == 16 && align_of::<RecoverResult>() == 8);
    assert!(size_of::<UploadConfig>() == 8 && align_of::<UploadConfig>() == 4);
    assert!(size_of::<UploadEnd>() == 1 && align_of::<UploadEnd>() == 1);
    assert!(size_of::<UploadError>() == 1 && align_of::<UploadError>() == 1);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<Target>() == 32 && align_of::<Target>() == 8);
    assert!(size_of::<HttpCall>() == 408 && align_of::<HttpCall>() == 8);
    assert!(size_of::<HttpRequestEffect>() == 384 && align_of::<HttpRequestEffect>() == 8);
    assert!(size_of::<HostOutcome>() == 120 && align_of::<HostOutcome>() == 8);
    assert!(size_of::<UploadAck>() == 40 && align_of::<UploadAck>() == 8);
    assert!(size_of::<UploadSpec>() == 72 && align_of::<UploadSpec>() == 8);
    assert!(size_of::<UploadFinish>() == 32 && align_of::<UploadFinish>() == 8);
    assert!(size_of::<UploadQueue>() == 72 && align_of::<UploadQueue>() == 8);
    assert!(size_of::<HostResult>() == 56 && align_of::<HostResult>() == 8);
    assert!(size_of::<NetFinish>() == 64 && align_of::<NetFinish>() == 8);
    assert!(size_of::<NetOut>() == 88 && align_of::<NetOut>() == 8);
    assert!(size_of::<NetMachine>() == 1408 && align_of::<NetMachine>() == 8);
    assert!(size_of::<PollSplit>() == 56 && align_of::<PollSplit>() == 8);
    assert!(size_of::<PollOut>() == 48 && align_of::<PollOut>() == 8);
    assert!(size_of::<LongPollMachine>() == 368 && align_of::<LongPollMachine>() == 8);
    assert!(size_of::<PollBatch<'_>>() == 32 && align_of::<PollBatch<'_>>() == 8);
    assert!(size_of::<StreamCmd>() == 40 && align_of::<StreamCmd>() == 8);
    assert!(size_of::<StreamFrame>() == 40 && align_of::<StreamFrame>() == 8);
    assert!(size_of::<StreamOut>() == 72 && align_of::<StreamOut>() == 8);
    assert!(size_of::<StreamMachine>() == 136 && align_of::<StreamMachine>() == 8);
    assert!(size_of::<InterestBatch>() == 48 && align_of::<InterestBatch>() == 8);
    assert!(size_of::<InterestOut>() == 48 && align_of::<InterestOut>() == 8);
    assert!(size_of::<InterestSet>() == 56 && align_of::<InterestSet>() == 8);
    assert!(size_of::<PollSpec>() == 40 && align_of::<PollSpec>() == 8);
    assert!(size_of::<EtagPoller>() == 56 && align_of::<EtagPoller>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<Target>() == 16 && align_of::<Target>() == 4);
    assert!(size_of::<HttpCall>() == 240 && align_of::<HttpCall>() == 8);
    assert!(size_of::<HttpRequestEffect>() == 216 && align_of::<HttpRequestEffect>() == 8);
    assert!(size_of::<HostOutcome>() == 88 && align_of::<HostOutcome>() == 8);
    assert!(size_of::<UploadAck>() == 32 && align_of::<UploadAck>() == 8);
    assert!(size_of::<UploadSpec>() == 56 && align_of::<UploadSpec>() == 8);
    assert!(size_of::<UploadFinish>() == 32 && align_of::<UploadFinish>() == 8);
    assert!(size_of::<UploadQueue>() == 48 && align_of::<UploadQueue>() == 8);
    assert!(size_of::<HostResult>() == 28 && align_of::<HostResult>() == 4);
    assert!(size_of::<NetFinish>() == 40 && align_of::<NetFinish>() == 8);
    assert!(size_of::<NetOut>() == 56 && align_of::<NetOut>() == 8);
    assert!(size_of::<NetMachine>() == 1352 && align_of::<NetMachine>() == 8);
    assert!(size_of::<PollSplit>() == 32 && align_of::<PollSplit>() == 4);
    assert!(size_of::<PollOut>() == 24 && align_of::<PollOut>() == 4);
    assert!(size_of::<LongPollMachine>() == 240 && align_of::<LongPollMachine>() == 8);
    assert!(size_of::<PollBatch<'_>>() == 16 && align_of::<PollBatch<'_>>() == 4);
    assert!(size_of::<StreamCmd>() == 24 && align_of::<StreamCmd>() == 4);
    assert!(size_of::<StreamFrame>() == 24 && align_of::<StreamFrame>() == 8);
    assert!(size_of::<StreamOut>() == 36 && align_of::<StreamOut>() == 4);
    assert!(size_of::<StreamMachine>() == 104 && align_of::<StreamMachine>() == 8);
    assert!(size_of::<InterestBatch>() == 32 && align_of::<InterestBatch>() == 8);
    assert!(size_of::<InterestOut>() == 24 && align_of::<InterestOut>() == 4);
    assert!(size_of::<InterestSet>() == 40 && align_of::<InterestSet>() == 8);
    assert!(size_of::<PollSpec>() == 24 && align_of::<PollSpec>() == 4);
    assert!(size_of::<EtagPoller>() == 48 && align_of::<EtagPoller>() == 8);
};
