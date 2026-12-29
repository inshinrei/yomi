use crate::tests_support::{call, ready};
use crate::{API_ERRORS_CAP, ApiError, ApiErrorKind, ApiErrorsRing, NetMachine, RequestScope};

#[test]
fn ring_overwrites_the_oldest_of_fifty() {
    let mut ring = ApiErrorsRing::new();
    for req_id in 0..51 {
        ring.push(ApiError {
            req_id,
            at_ms: req_id,
            status: 503,
            kind: ApiErrorKind::Http,
        });
    }
    assert_eq!(ring.len(), API_ERRORS_CAP);
    assert_eq!(ring.get(0).unwrap().req_id, 1);
    assert_eq!(ring.get(49).unwrap().req_id, 50);
    assert!(ring.get(50).is_none());
}

#[test]
fn machine_ring_keeps_the_latest_fifty_offline_errors() {
    let mut machine = NetMachine::with_defaults();
    let mut out = Vec::new();
    for req_id in 1..=51 {
        machine
            .submit(call(req_id, RequestScope::Anonymous), req_id, &mut out)
            .unwrap();
        out.clear();
    }
    assert_eq!(machine.errors().len(), 50);
    assert_eq!(machine.errors().get(0).unwrap().req_id, 2);
    assert_eq!(machine.errors().get(49).unwrap().req_id, 51);
}

#[test]
fn blob_slice_body_is_accepted_on_send() {
    let mut machine = NetMachine::with_defaults();
    ready(&mut machine);
    let mut call = call(60, RequestScope::Anonymous);
    call.body = crate::RequestBody::BlobSlice {
        blob: yomi_storage::BlobId([7; 16]),
        offset: 4,
        len: 8,
    };
    let mut out = Vec::new();
    machine.submit(call, 0, &mut out).unwrap();
    match &out[0] {
        crate::NetOut::Send(effect) => match &effect.body {
            crate::RequestBody::BlobSlice { blob, offset, len } => {
                assert_eq!(blob.0, [7; 16]);
                assert_eq!(*offset, 4);
                assert_eq!(*len, 8);
            }
            _ => panic!("expected blob slice"),
        },
        _ => panic!("expected send"),
    }
}
