use compact_str::CompactString;

/// Default ETag cap. Longer values are rejected.
pub const ETAG_MAX_BYTES: usize = 128;

/// Visible ASCII, no CTL, length in `1..=max_bytes`.
pub(crate) fn etag_ok(etag: &str, max_bytes: usize) -> bool {
    let len = etag.len();
    len > 0 && len <= max_bytes && etag.bytes().all(|byte| (0x20..0x7f).contains(&byte))
}

pub(crate) fn take_etag(raw: Option<CompactString>, max_bytes: usize) -> Option<CompactString> {
    raw.filter(|value| etag_ok(value, max_bytes))
}
