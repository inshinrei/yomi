use alloc::vec::Vec;

use compact_str::CompactString;
use smallvec::SmallVec;
use yomi_storage::UploadRow;

use crate::types::{HttpCall, HttpMethod, RequestBody, RetryLimit, Target};
use crate::upload::req_id_for;

pub(crate) fn chunk_body_ok(body: &RequestBody) -> bool {
    matches!(body, RequestBody::BlobSlice { len, .. } if *len > 0)
}

pub(crate) fn create_call(row: &UploadRow) -> HttpCall {
    let mut headers = SmallVec::new();
    headers.push((
        CompactString::from("Upload-Length"),
        digits(row.total_bytes),
    ));
    headers.push((
        CompactString::from("Content-Range"),
        star_range(row.total_bytes),
    ));
    headers.push((
        CompactString::from("Tus-Resumable"),
        CompactString::from("1.0.0"),
    ));
    HttpCall {
        req_id: req_id_for(row.upload_id),
        method: HttpMethod::Post,
        target: target_of(&row.create_url),
        headers,
        body: RequestBody::Bytes(Vec::new()),
        timeout_ms: 0,
        retry: RetryLimit::ExtraTries(3),
        dedupe: None,
        endpoint: None,
    }
}

pub(crate) fn query_call(row: &UploadRow, url: &str) -> HttpCall {
    let mut headers = SmallVec::new();
    headers.push((
        CompactString::from("Tus-Resumable"),
        CompactString::from("1.0.0"),
    ));
    HttpCall {
        req_id: req_id_for(row.upload_id),
        method: HttpMethod::Head,
        target: target_of(url),
        headers,
        body: RequestBody::Bytes(Vec::new()),
        timeout_ms: 0,
        retry: RetryLimit::ExtraTries(3),
        dedupe: None,
        endpoint: None,
    }
}

pub(crate) fn chunk_call(row: &UploadRow, url: &str) -> HttpCall {
    let remain = row.total_bytes.saturating_sub(row.acked_offset);
    let len = remain.min(u64::from(row.chunk_bytes)) as u32;
    let body = RequestBody::BlobSlice {
        blob: row.blob,
        offset: row.acked_offset,
        len,
    };
    let end = row
        .acked_offset
        .saturating_add(u64::from(len))
        .saturating_sub(1);
    let mut headers = SmallVec::new();
    headers.push((
        CompactString::from("Upload-Offset"),
        digits(row.acked_offset),
    ));
    headers.push((
        CompactString::from("Content-Range"),
        byte_range(row.acked_offset, end, row.total_bytes),
    ));
    headers.push((
        CompactString::from("Content-Type"),
        CompactString::from("application/offset+octet-stream"),
    ));
    headers.push((
        CompactString::from("Tus-Resumable"),
        CompactString::from("1.0.0"),
    ));
    HttpCall {
        req_id: req_id_for(row.upload_id),
        method: HttpMethod::Patch,
        target: target_of(url),
        headers,
        body,
        timeout_ms: 0,
        retry: RetryLimit::ExtraTries(3),
        dedupe: None,
        endpoint: None,
    }
}

fn target_of(url: &str) -> Target {
    Target::Session(CompactString::from(url))
}

fn digits(value: u64) -> CompactString {
    let mut buf = [0u8; 20];
    let mut n = value;
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let mut out = CompactString::new("");
    while i < buf.len() {
        out.push(char::from(buf[i]));
        i += 1;
    }
    out
}

fn star_range(total: u64) -> CompactString {
    let mut out = CompactString::from("bytes */");
    out.push_str(&digits(total));
    out
}

fn byte_range(start: u64, end: u64, total: u64) -> CompactString {
    let mut out = CompactString::from("bytes ");
    out.push_str(&digits(start));
    out.push('-');
    out.push_str(&digits(end));
    out.push('/');
    out.push_str(&digits(total));
    out
}
