use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::CancelGen;

use crate::types::{
    FinishKind, FlightKey, HttpCall, HttpRequestEffect, NetAbort, NetFinish, NetOut, RequestScope,
    Target,
};

pub(crate) type FlightId = (RequestScope, FlightKey);

pub(crate) fn flight_id(call: &HttpCall) -> Option<FlightId> {
    call.dedupe.map(|key| (scope_of(call), key))
}

fn scope_of(call: &HttpCall) -> RequestScope {
    match call.target {
        Target::Session(_) => RequestScope::Session,
        Target::Anonymous(_) => RequestScope::Anonymous,
    }
}

pub(crate) enum HoldState {
    Waiting,
    Inflight {
        cancel_gen: CancelGen,
        deadline_ms: u64,
    },
    Retry {
        due_ms: u64,
    },
    Throttle {
        due_ms: u64,
    },
    Parked {
        status: u16,
        body: Vec<u8>,
    },
}

pub(crate) struct Held {
    pub call: HttpCall,
    pub attempt: u8,
    pub state: HoldState,
    pub recovered: bool,
    pub sent_burst: u32,
}

pub(crate) fn finish(
    req_id: u64,
    status: u16,
    kind: FinishKind,
    body: Vec<u8>,
    etag: Option<CompactString>,
    out: &mut NetOut,
) {
    out.finish.push(NetFinish {
        req_id,
        status,
        kind,
        body,
        etag,
    });
}

pub(crate) fn abort(req_id: u64, cancel_gen: CancelGen, out: &mut NetOut) {
    out.abort.push(NetAbort { req_id, cancel_gen });
}

pub(crate) fn fanout(
    waiters: &[u64],
    status: u16,
    kind: FinishKind,
    body: Vec<u8>,
    etag: Option<CompactString>,
    out: &mut NetOut,
) {
    let Some((last, rest)) = waiters.split_last() else {
        return;
    };
    for req_id in rest {
        finish(*req_id, status, kind, body.clone(), etag.clone(), out);
    }
    finish(*last, status, kind, body, etag, out);
}

pub(crate) enum ReadyTarget<'a> {
    Anonymous(&'a str),
    Session { base: &'a str, path: &'a str },
}

impl ReadyTarget<'_> {
    pub(crate) fn url(self) -> CompactString {
        match self {
            Self::Anonymous(url) => CompactString::from(url),
            Self::Session { base, path } => {
                if path.starts_with("https://") || path.starts_with("http://") {
                    CompactString::from(path)
                } else {
                    join(base, path)
                }
            }
        }
    }

    pub(crate) fn scope(&self) -> RequestScope {
        match self {
            Self::Anonymous(_) => RequestScope::Anonymous,
            Self::Session { .. } => RequestScope::Session,
        }
    }
}

pub(crate) fn ready_target<'a>(
    online: bool,
    paused: bool,
    session_live: bool,
    recovering: bool,
    api_base: Option<&'a str>,
    call: &'a HttpCall,
) -> Option<ReadyTarget<'a>> {
    if !online || paused {
        return None;
    }
    match &call.target {
        Target::Anonymous(url) => Some(ReadyTarget::Anonymous(url)),
        Target::Session(path) => {
            if !session_live || recovering {
                return None;
            }
            api_base.map(|base| ReadyTarget::Session { base, path })
        }
    }
}

pub(crate) fn is_session(call: &HttpCall) -> bool {
    matches!(call.target, Target::Session(_))
}

pub(crate) fn push_send(
    call: &HttpCall,
    url: CompactString,
    cancel_gen: CancelGen,
    scope: RequestScope,
    out: &mut NetOut,
) {
    out.send.push(HttpRequestEffect {
        req_id: call.req_id,
        method: call.method,
        url,
        headers: call.headers.clone(),
        body: call.body.clone(),
        timeout_ms: call.timeout_ms,
        cancel_gen,
        scope,
    });
}

fn join(base: &str, path: &str) -> CompactString {
    let mut url = CompactString::from(base.trim_end_matches('/'));
    if !path.starts_with('/') {
        url.push('/');
    }
    url.push_str(path);
    url
}
