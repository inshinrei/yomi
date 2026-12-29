/// Absolute http/https cursor with no userinfo. The host attaches credentials at send time.
pub fn poll_url_ok(url: &str, max_bytes: u16) -> bool {
    if url.is_empty() || url.len() > usize::from(max_bytes) {
        return false;
    }
    let rest = if let Some(rest) = url.strip_prefix("https://") {
        rest
    } else if let Some(rest) = url.strip_prefix("http://") {
        rest
    } else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('/') {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty() && !authority.contains('@')
}
