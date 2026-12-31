use compact_str::CompactString;
use yomi_storage::{http_origin, relative_path_ok, same_http_origin, url_ok};

use crate::types::Target;

pub(crate) fn upload_target(url: &str, api_base: Option<&str>) -> Result<Target, ()> {
    if url_ok(url).is_err() {
        return Err(());
    }
    if relative_path_ok(url) {
        return Ok(Target::Session(CompactString::from(url)));
    }
    match api_base {
        Some(base) if same_http_origin(url, base) => Ok(Target::Session(CompactString::from(url))),
        _ => Ok(Target::Anonymous(CompactString::from(url))),
    }
}

pub(crate) fn resolve_location(
    location: &str,
    api_base: Option<&str>,
) -> Result<CompactString, ()> {
    if url_ok(location).is_err() {
        return Err(());
    }
    if http_origin(location).is_some() {
        return Ok(CompactString::from(location));
    }
    if !relative_path_ok(location) {
        return Err(());
    }
    let Some(base) = api_base else {
        return Err(());
    };
    let (scheme, authority) = http_origin(base).ok_or(())?;
    let mut url = CompactString::from(scheme);
    url.push_str("://");
    url.push_str(authority);
    url.push_str(location);
    Ok(url)
}
