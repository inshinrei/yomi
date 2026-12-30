use yomi_storage::POLL_URL_MAX_BYTES;

/// Absolute http/https cursor with no userinfo. The host attaches credentials at send time.
pub(crate) fn poll_url_ok(url: &str) -> bool {
    if url.is_empty() || url.len() > POLL_URL_MAX_BYTES {
        return false;
    }
    if url
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control() || byte == b'\\')
    {
        return false;
    }
    origin(url).is_some()
}

/// A rotated cursor must keep the current scheme and authority.
pub(crate) fn poll_url_rotate_ok(current: &str, next: &str) -> bool {
    poll_url_ok(next) && origin(current) == origin(next)
}

fn origin(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = if let Some(rest) = url.strip_prefix("https://") {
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
