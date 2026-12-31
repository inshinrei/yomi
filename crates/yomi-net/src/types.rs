use alloc::vec::Vec;

use compact_str::CompactString;
use smallvec::SmallVec;
use yomi_prim::CancelGen;
use yomi_storage::BlobId;

/// HTTP method carried on a host-executed request. No credentials live here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HttpMethod {
    Get = 0,
    Post = 1,
    Put = 2,
    Patch = 3,
    Delete = 4,
    Head = 5,
}

impl HttpMethod {
    /// GET, HEAD, PUT, and DELETE retry under [`RetryLimit::MethodDefault`].
    pub(crate) fn retries_by_default(self) -> bool {
        matches!(self, Self::Get | Self::Head | Self::Put | Self::Delete)
    }
}

/// Per-call retry budget, clamped by [`crate::RetryConfig::extra_tries`].
///
/// [`Self::MethodDefault`] retries GET, HEAD, PUT, and DELETE up to the config
/// limit. POST and PATCH finish on the first retryable failure unless the call
/// sets [`Self::ExtraTries`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetryLimit {
    MethodDefault,
    ExtraTries(u8),
}

/// Whether the host should attach session credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RequestScope {
    Session = 0,
    Anonymous = 1,
}

/// Session paths compose with the machine API base. Anonymous URLs are absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Session(CompactString),
    Anonymous(CompactString),
}

/// Request payload. Media stays behind `BlobId`; the host reads the slice at send time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestBody {
    Bytes(Vec<u8>),
    BlobSlice { blob: BlobId, offset: u64, len: u32 },
}

/// Caller-supplied single-flight key. An explicit key is honored for any method.
/// The caller vouches that the call is an idempotent read. Calls without a key
/// stay undeduplicated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FlightKey(pub u64);

/// App-declared endpoint id for one token bucket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EndpointId(pub u16);

/// Codec-classified auth failure. `yomi-net` never inspects app codes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum AuthClass {
    #[default]
    NotAuth = 0,
    RefreshCredentials = 1,
    RestartSession = 2,
    RequiresUser = 3,
}

/// One recovery the host must run. Refresh and restart stay distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RecoverKind {
    Refresh = 0,
    Restart = 1,
}

/// Single-flight recovery request emitted to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthRecover {
    pub recover_id: u64,
    pub kind: RecoverKind,
}

/// Host result for one recovery. A stale `recover_id` is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoverResult {
    pub recover_id: u64,
    pub ok: bool,
}

/// One submitted call. The L4 host attaches credentials when it executes the effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpCall {
    pub req_id: u64,
    pub method: HttpMethod,
    pub target: Target,
    pub headers: SmallVec<[(CompactString, CompactString); 6]>,
    pub body: RequestBody,
    pub timeout_ms: u32,
    pub retry: RetryLimit,
    /// When set, concurrent calls with the same scope and key share one flight.
    /// The caller vouches that this call is an idempotent read.
    pub dedupe: Option<FlightKey>,
    pub endpoint: Option<EndpointId>,
}

/// Pure descriptor the L4 host executes with `fetch` or `URLSession`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequestEffect {
    pub req_id: u64,
    pub method: HttpMethod,
    pub url: CompactString,
    pub headers: SmallVec<[(CompactString, CompactString); 6]>,
    pub body: RequestBody,
    pub timeout_ms: u32,
    pub cancel_gen: CancelGen,
    pub scope: RequestScope,
}

/// Host result kind for one attempt. `etag` is the response `ETag` when present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostResult {
    Http {
        status: u16,
        body: Vec<u8>,
        etag: Option<CompactString>,
    },
    Transport,
    Timeout,
}

/// Host result for one attempt. A stale `cancel_gen` is dropped.
/// `retry_after_ms` is the host-parsed `Retry-After` delay. `auth` is the codec class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostOutcome {
    pub req_id: u64,
    pub cancel_gen: CancelGen,
    pub retry_after_ms: Option<u32>,
    pub auth: AuthClass,
    pub result: HostResult,
    /// Host-parsed upload acknowledgement. Absent on non-upload replies.
    pub upload: Option<UploadAck>,
}

/// Host-parsed tus `Upload-Offset` / `Location`, or Content-Range/Range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadAck {
    pub offset: Option<u64>,
    pub url: Option<CompactString>,
}

impl HostOutcome {
    /// Outcome with no `Retry-After` and no auth classification.
    pub fn plain(req_id: u64, cancel_gen: CancelGen, result: HostResult) -> Self {
        Self {
            req_id,
            cancel_gen,
            retry_after_ms: None,
            auth: AuthClass::NotAuth,
            result,
            upload: None,
        }
    }
}

/// Why a call finished. Exhausted retries keep the last cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FinishKind {
    Ok = 0,
    Http = 1,
    Transport = 2,
    Timeout = 3,
    Offline = 4,
    Cancelled = 5,
    Auth = 6,
}

/// Terminal result for one `req_id`. `body` is wire bytes for the codec edge.
/// `etag` is the response `ETag` after validation; invalid values are dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetFinish {
    pub req_id: u64,
    pub status: u16,
    pub kind: FinishKind,
    pub body: Vec<u8>,
    pub etag: Option<CompactString>,
}

/// Host must stop this in-flight attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetAbort {
    pub req_id: u64,
    pub cancel_gen: CancelGen,
}

/// Collected machine output. A struct avoids boxing every send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetOut {
    pub send: Vec<HttpRequestEffect>,
    pub abort: Vec<NetAbort>,
    pub finish: Vec<NetFinish>,
    pub recover: Option<AuthRecover>,
}

impl NetOut {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.send.clear();
        self.abort.clear();
        self.finish.clear();
        self.recover = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ApiHealth {
    Available = 0,
    Unavailable = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ApiErrorKind {
    Http = 0,
    Transport = 1,
    Timeout = 2,
}

/// Fixed ring entry. Copy, no heap, so push after init allocates nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApiError {
    pub req_id: u64,
    pub at_ms: u64,
    pub status: u16,
    pub kind: ApiErrorKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    Full,
    Duplicate,
    UnknownEndpoint,
    Rate,
    Reserved,
}
