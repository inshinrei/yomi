use alloc::vec::Vec;

use compact_str::CompactString;
use yomi_prim::CancelGen;

use crate::types::{
    FinishKind, FlightKey, HttpCall, HttpRequestEffect, NetAbort, NetFinish, NetOut, RequestScope,
    SessionGen, Target,
};

#[derive(Clone, Copy)]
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
    Follow {
        key: FlightKey,
    },
    Parked,
    Wire {
        cancel_gen: CancelGen,
        deadline_ms: u64,
        key: FlightKey,
    },
}

pub(crate) struct Held {
    pub call: HttpCall,
    pub attempt: u8,
    pub state: HoldState,
    pub recovered: bool,
    pub sent_epoch: u32,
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

pub(crate) fn drop_held(held: Held, kind: FinishKind, out: &mut NetOut) {
    match held.state {
        HoldState::Inflight { cancel_gen, .. } | HoldState::Wire { cancel_gen, .. } => {
            abort(held.call.req_id, cancel_gen, out);
        }
        HoldState::Waiting
        | HoldState::Retry { .. }
        | HoldState::Throttle { .. }
        | HoldState::Follow { .. }
        | HoldState::Parked => {}
    }
    if !matches!(held.state, HoldState::Wire { .. }) {
        finish(held.call.req_id, 0, kind, Vec::new(), None, out);
    }
}

pub(crate) fn fanout(
    waiters: &[u64],
    status: u16,
    kind: FinishKind,
    body: &[u8],
    etag: Option<&CompactString>,
    out: &mut NetOut,
) {
    for req_id in waiters {
        finish(*req_id, status, kind, body.to_vec(), etag.cloned(), out);
    }
}

pub(crate) enum ReadyTarget<'a> {
    Anonymous(&'a str),
    Session { base: &'a str, path: &'a str },
}

impl ReadyTarget<'_> {
    pub(crate) fn url(self) -> CompactString {
        match self {
            Self::Anonymous(url) => CompactString::from(url),
            Self::Session { base, path } => join(base, path),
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
    session_gen: SessionGen,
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
        session_gen,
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
