use yomi_core::{Event, NetEffect, NetOutcomeBytes};

use crate::types::{FinishKind, HttpCall, HttpRoute, NetFinish, RequestBody};

/// Map a core `Effect::Net` ticket onto an L2 call.
///
/// `yomi-core` stays HTTP-agnostic: `NetEffect` carries `req_id` and opaque payload
/// bytes only. Method, URL, headers, timeout, scope, cancel generation, and session
/// generation come from the L2 caller that owns the endpoint table. The host then
/// executes the `HttpRequestEffect` this machine emits. Core never sees that effect.
pub(crate) fn call_from_core(effect: NetEffect, route: HttpRoute) -> HttpCall {
    let body = if effect.body.is_empty() {
        RequestBody::Empty
    } else {
        RequestBody::Bytes(effect.body)
    };
    HttpCall {
        req_id: effect.req_id,
        route,
        body,
    }
}

/// Encode a terminal L2 finish as the `Event::NetResult` `CoreEngine::step` consumes.
///
/// Layout: status `u16` little-endian, `FinishKind` byte, then response body.
pub fn finish_event(finish: NetFinish) -> Event {
    let mut bytes = Vec::with_capacity(3usize.saturating_add(finish.body.len()));
    bytes.extend_from_slice(&finish.status.to_le_bytes());
    bytes.push(finish.kind as u8);
    bytes.extend_from_slice(&finish.body);
    Event::NetResult {
        req_id: finish.req_id,
        outcome: NetOutcomeBytes::new(bytes),
    }
}

/// Decode the status and kind prefix written by [`finish_event`].
pub fn decode_finish_prefix(outcome: &[u8]) -> Option<(u16, FinishKind, &[u8])> {
    if outcome.len() < 3 {
        return None;
    }
    let status = u16::from_le_bytes([outcome[0], outcome[1]]);
    let kind = match outcome[2] {
        0 => FinishKind::Ok,
        1 => FinishKind::Http,
        2 => FinishKind::Transport,
        3 => FinishKind::Timeout,
        4 => FinishKind::Offline,
        5 => FinishKind::Cancelled,
        6 => FinishKind::Exhausted,
        _ => return None,
    };
    Some((status, kind, &outcome[3..]))
}
