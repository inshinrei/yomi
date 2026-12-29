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

/// Session calls wait for URL, live session, and a finished recovery flight.
/// Anonymous calls skip the session and recovery waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RequestScope {
    Session = 0,
    Anonymous = 1,
}

/// Request payload. Media stays behind `BlobId`; the host reads the slice at send time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestBody {
    Empty,
    Bytes(Vec<u8>),
    BlobSlice { blob: BlobId, offset: u64, len: u32 },
}

/// L2 HTTP route. The L4 host attaches credentials when it executes the effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRoute {
    pub method: HttpMethod,
    pub url: CompactString,
    pub headers: SmallVec<[(CompactString, CompactString); 6]>,
    pub timeout_ms: u32,
    pub scope: RequestScope,
    pub session_gen: u32,
}

/// One submitted call. `req_id` is the same id core put on `NetEffect`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpCall {
    pub req_id: u64,
    pub route: HttpRoute,
    pub body: RequestBody,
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
    pub session_gen: u32,
}

/// Host result for one attempt. Stale `cancel_gen` or `session_gen` is dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostOutcome {
    Http {
        req_id: u64,
        cancel_gen: CancelGen,
        session_gen: u32,
        status: u16,
        body: Vec<u8>,
    },
    Transport {
        req_id: u64,
        cancel_gen: CancelGen,
        session_gen: u32,
    },
    Timeout {
        req_id: u64,
        cancel_gen: CancelGen,
        session_gen: u32,
    },
}

impl HostOutcome {
    pub fn req_id(&self) -> u64 {
        match self {
            Self::Http { req_id, .. }
            | Self::Transport { req_id, .. }
            | Self::Timeout { req_id, .. } => *req_id,
        }
    }

    pub fn cancel_gen(&self) -> CancelGen {
        match self {
            Self::Http { cancel_gen, .. }
            | Self::Transport { cancel_gen, .. }
            | Self::Timeout { cancel_gen, .. } => *cancel_gen,
        }
    }

    pub fn session_gen(&self) -> u32 {
        match self {
            Self::Http { session_gen, .. }
            | Self::Transport { session_gen, .. }
            | Self::Timeout { session_gen, .. } => *session_gen,
        }
    }
}

/// Why a call finished. Retryable kinds are 5xx, 429, transport, and timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FinishKind {
    Ok = 0,
    Http = 1,
    Transport = 2,
    Timeout = 3,
    Offline = 4,
    Cancelled = 5,
    Exhausted = 6,
}

/// Terminal result for one `req_id`. The host turns this into `Event::NetResult`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetFinish {
    pub req_id: u64,
    pub status: u16,
    pub kind: FinishKind,
    pub body: Vec<u8>,
}

/// Machine output: a host send, or a terminal finish.
/// `Send` is boxed so the enum stays close to `NetFinish` instead of 384 B.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetOut {
    Send(Box<HttpRequestEffect>),
    Finish(NetFinish),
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
    Offline = 3,
    Exhausted = 4,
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
    WaitFull,
    InflightFull,
    Duplicate,
}
