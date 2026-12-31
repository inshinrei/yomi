use compact_str::CompactString;

use crate::types::Target;

pub(crate) fn upload_target(url: &str, api_base: Option<&str>) -> Result<Target, ()> {
    if url.starts_with('/') {
        return Ok(Target::Session(CompactString::from(url)));
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(());
    }
    match api_base {
        Some(base) if same_origin(url, base) => Ok(Target::Session(CompactString::from(url))),
        _ => Ok(Target::Anonymous(CompactString::from(url))),
    }
}

pub(crate) fn resolve_location(
    location: &str,
    api_base: Option<&str>,
) -> Result<CompactString, ()> {
    if location.starts_with("https://") || location.starts_with("http://") {
        return Ok(CompactString::from(location));
    }
    if !location.starts_with('/') {
        return Err(());
    }
    let Some(base) = api_base else {
        return Err(());
    };
    let mut url = CompactString::from(origin(base).ok_or(())?);
    url.push_str(location);
    Ok(url)
}

fn same_origin(url: &str, base: &str) -> bool {
    match (origin(url), origin(base)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn origin(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host_end = rest.find('/').unwrap_or(rest.len());
    let scheme_len = url.len() - rest.len();
    Some(&url[..scheme_len + host_end])
}
