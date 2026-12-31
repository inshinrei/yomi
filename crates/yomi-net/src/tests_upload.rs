use yomi_storage::{BlobId, UploadRow};

use crate::types::Target;
use crate::upload_http::chunk_call;
use crate::upload_url::{resolve_location, upload_target};
use crate::{HttpMethod, RequestBody, UPLOAD_REQ_BASE};

fn row(offset: u64) -> UploadRow {
    UploadRow {
        upload_id: 1,
        parent_kind: 1,
        parent_local: 9,
        blob: BlobId([3; 16]),
        total_bytes: 20,
        chunk_bytes: 8,
        acked_offset: offset,
        upload_url: Some("/v1/uploads/1".into()),
        create_url: "/v1/uploads".into(),
        created_at_ms: 1,
        after_seq: 0,
    }
}

#[test]
fn chunk_effects_carry_only_blob_slice() {
    match chunk_call(
        &row(8),
        UPLOAD_REQ_BASE + 1,
        Target::Session("/v1/uploads/1".into()),
    )
    .body
    {
        RequestBody::BlobSlice { blob, offset, len } => {
            assert_eq!(blob, BlobId([3; 16]));
            assert_eq!(offset, 8);
            assert_eq!(len, 8);
        }
        RequestBody::Bytes(_) => panic!("chunk body must be BlobSlice"),
    }
}

#[test]
fn chunk_call_never_uses_a_bytes_body() {
    let call = chunk_call(
        &row(0),
        UPLOAD_REQ_BASE + 1,
        Target::Session("/v1/uploads/1".into()),
    );
    assert_eq!(call.method, HttpMethod::Patch);
    assert!(matches!(call.body, RequestBody::BlobSlice { .. }));
    assert!(!matches!(call.body, RequestBody::Bytes(_)));
}

#[test]
fn upload_http_source_keeps_chunk_bodies_on_blob_slice() {
    let src = include_str!("upload_http.rs");
    let chunk = src
        .split("pub(crate) fn chunk_call")
        .nth(1)
        .expect("chunk_call");
    let chunk = chunk.split("fn digits").next().expect("chunk body");
    assert!(chunk.contains("RequestBody::BlobSlice"));
    assert!(!chunk.contains("RequestBody::Bytes"));
}

#[test]
fn relative_location_resolves_against_the_session_base() {
    let url = resolve_location("/v1/uploads/1", Some("https://api.example/v1")).unwrap();
    assert_eq!(url.as_str(), "https://api.example/v1/uploads/1");
    assert_eq!(
        upload_target(url.as_str(), Some("https://api.example/v1")).unwrap(),
        Target::Session(url)
    );
}

#[test]
fn foreign_absolute_location_is_anonymous() {
    let target =
        upload_target("https://cdn.example/blob/1", Some("https://api.example/v1")).unwrap();
    assert_eq!(
        target,
        Target::Anonymous("https://cdn.example/blob/1".into())
    );
}

#[test]
fn upload_url_rejects_userinfo() {
    assert!(yomi_storage::url_ok("https://user:secret@api.example/v1").is_err());
}

#[test]
fn upload_url_rejects_an_empty_host() {
    assert!(yomi_storage::url_ok("https:///v1").is_err());
}

#[test]
fn upload_url_rejects_control_bytes() {
    assert!(yomi_storage::url_ok("https://api.example/v1\n").is_err());
}

#[test]
fn upload_url_rejects_a_backslash() {
    assert!(yomi_storage::url_ok("https://api.example/v1\\x").is_err());
}

#[test]
fn upload_url_rejects_a_protocol_relative_url() {
    assert!(yomi_storage::url_ok("//cdn.example/blob").is_err());
    assert!(upload_target("//cdn.example/blob", Some("https://api.example")).is_err());
}

#[test]
fn upload_url_ends_the_authority_at_query_and_fragment() {
    assert!(yomi_storage::url_ok("https://api.example?x=1").is_ok());
    assert!(yomi_storage::url_ok("https://api.example#frag").is_ok());
}

#[test]
fn upload_origin_compares_scheme_and_host_case_insensitively() {
    assert_eq!(
        upload_target(
            "HTTPS://API.EXAMPLE/v1/uploads/1",
            Some("https://api.example/v1")
        )
        .unwrap(),
        Target::Session("HTTPS://API.EXAMPLE/v1/uploads/1".into())
    );
}

#[test]
fn same_origin_absolute_location_stays_session_scoped() {
    let target = upload_target(
        "https://api.example/v1/uploads/1",
        Some("https://api.example/v1"),
    )
    .unwrap();
    assert_eq!(
        target,
        Target::Session("https://api.example/v1/uploads/1".into())
    );
}
