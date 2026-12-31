/// Shared http/https URL checks. Upload paths may also be a single-slash relative path.
pub fn url_bytes_ok(url: &str) -> bool {
    !url.is_empty()
        && !url
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control() || byte == b'\\')
}

/// Scheme and authority. The authority ends at `/`, `?`, or `#`.
pub fn http_origin(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = split_scheme(url)?;
    if rest.is_empty() || rest.starts_with('/') {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some((scheme, authority))
}

pub fn relative_path_ok(url: &str) -> bool {
    url.starts_with('/') && !url.starts_with("//") && url_bytes_ok(url)
}

pub fn same_http_origin(left: &str, right: &str) -> bool {
    match (http_origin(left), http_origin(right)) {
        (Some((left_scheme, left_host)), Some((right_scheme, right_host))) => {
            left_scheme.eq_ignore_ascii_case(right_scheme)
                && left_host.eq_ignore_ascii_case(right_host)
        }
        _ => false,
    }
}

fn split_scheme(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.eq_ignore_ascii_case("https") {
        Some(("https", rest))
    } else if scheme.eq_ignore_ascii_case("http") {
        Some(("http", rest))
    } else {
        None
    }
}
