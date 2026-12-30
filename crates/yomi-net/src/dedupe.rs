use crate::types::{FlightKey, HttpCall, HttpMethod, RequestScope, Target};

pub(crate) type FlightId = (RequestScope, FlightKey);

pub(crate) fn flight_id(call: &HttpCall) -> Option<FlightId> {
    match (call.dedupe, call.method) {
        (Some(key), HttpMethod::Get | HttpMethod::Head) => Some((scope_of(call), key)),
        _ => None,
    }
}

pub(crate) fn scope_of(call: &HttpCall) -> RequestScope {
    match call.target {
        Target::Session(_) => RequestScope::Session,
        Target::Anonymous(_) => RequestScope::Anonymous,
    }
}
