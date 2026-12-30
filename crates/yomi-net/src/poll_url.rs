use compact_str::CompactString;
use yomi_storage::POLL_URL_MAX_BYTES;

use crate::stream::StreamKind;

pub(crate) const CRED_QUERY_MAX: usize = 8;
pub(crate) const CRED_NAME_MAX: usize = 64;

/// Absolute http/https cursor with no userinfo. The host attaches credentials at send time.
pub(crate) fn poll_url_ok(url: &str) -> bool {
    url_ok(url, false)
}

/// WebSocket URLs are ws/wss. SSE URLs stay http/https.
pub(crate) fn stream_url_ok(kind: StreamKind, url: &str) -> bool {
    url_ok(url, matches!(kind, StreamKind::WebSocket))
}

/// A rotated cursor must keep the current scheme and authority.
pub(crate) fn poll_url_rotate_ok(current: &str, next: &str) -> bool {
    poll_url_ok(next) && origin(current, false) == origin(next, false)
}

pub(crate) fn cred_query_ok(names: &[&str]) -> bool {
    if names.len() > CRED_QUERY_MAX {
        return false;
    }
    names.iter().all(|name| {
        !name.is_empty()
            && name.len() <= CRED_NAME_MAX
            && !name.bytes().any(|byte| {
                byte.is_ascii_whitespace()
                    || byte.is_ascii_control()
                    || matches!(byte, b'=' | b'&' | b'?' | b'#' | b'\\')
            })
    })
}

/// Drop declared credential query parameters. Other parameters and the fragment stay.
pub(crate) fn strip_cred_query(url: &str, names: &[CompactString]) -> CompactString {
    if names.is_empty() {
        return CompactString::from(url);
    }
    let (before_frag, frag) = match url.split_once('#') {
        Some((head, frag)) => (head, Some(frag)),
        None => (url, None),
    };
    let Some((base, query)) = before_frag.split_once('?') else {
        return CompactString::from(url);
    };
    let mut out = CompactString::from(base);
    let mut kept = false;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let name = pair.split_once('=').map(|(name, _)| name).unwrap_or(pair);
        if names.iter().any(|cred| cred.as_str() == name) {
            continue;
        }
        out.push(if kept { '&' } else { '?' });
        kept = true;
        out.push_str(pair);
    }
    if let Some(frag) = frag {
        out.push('#');
        out.push_str(frag);
    }
    out
}

fn url_ok(url: &str, websocket: bool) -> bool {
    if url.is_empty() || url.len() > POLL_URL_MAX_BYTES {
        return false;
    }
    if url
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control() || byte == b'\\')
    {
        return false;
    }
    origin(url, websocket).is_some()
}

fn origin(url: &str, websocket: bool) -> Option<(&str, &str)> {
    let (scheme, rest) = if websocket {
        if let Some(rest) = url.strip_prefix("wss://") {
            ("wss", rest)
        } else {
            ("ws", url.strip_prefix("ws://")?)
        }
    } else if let Some(rest) = url.strip_prefix("https://") {
        ("https", rest)
    } else {
        ("http", url.strip_prefix("http://")?)
    };
    if rest.is_empty() || rest.starts_with('/') {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some((scheme, authority))
}
