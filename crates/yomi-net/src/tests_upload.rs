use yomi_storage::{BlobId, UploadRow};

use crate::upload_http::chunk_call;
use crate::{HttpMethod, RequestBody};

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
    }
}

#[test]
fn chunk_effects_carry_only_blob_slice() {
    match chunk_call(&row(8), "/v1/uploads/1").body {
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
    let call = chunk_call(&row(0), "/v1/uploads/1");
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
    let chunk = chunk.split("fn target_of").next().expect("chunk body");
    assert!(chunk.contains("RequestBody::BlobSlice"));
    assert!(!chunk.contains("RequestBody::Bytes"));
}
