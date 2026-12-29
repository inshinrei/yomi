use crate::tests_support::{call, http, ready, send_gen};
use crate::{
    API_ERRORS_CAP, ApiError, ApiErrorKind, ApiErrorsRing, NetMachine, NetOut, RequestScope,
};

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
fn machine_ring_keeps_the_latest_fifty_api_errors() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut out = NetOut::new();
    for req_id in 1..=51 {
        machine
            .submit(call(req_id, RequestScope::Anonymous), &mut out)
            .unwrap();
        let cancel_gen = send_gen(&out);
        out.clear();
        machine.on_outcome(http(req_id, cancel_gen, 503), req_id, 0, &mut out);
        out.clear();
        machine.cancel(req_id, &mut out);
        out.clear();
    }
    assert_eq!(machine.errors().len(), 50);
    assert_eq!(machine.errors().get(0).unwrap().req_id, 2);
    assert_eq!(machine.errors().get(49).unwrap().req_id, 51);
}

#[test]
fn blob_slice_body_is_accepted_on_send() {
    let mut machine = NetMachine::default();
    ready(&mut machine);
    let mut call = call(60, RequestScope::Anonymous);
    call.body = crate::RequestBody::BlobSlice {
        blob: yomi_storage::BlobId([7; 16]),
        offset: 4,
        len: 8,
    };
    let mut out = NetOut::new();
    machine.submit(call, &mut out).unwrap();
    match &out.send[0].body {
        crate::RequestBody::BlobSlice { blob, offset, len } => {
            assert_eq!(blob.0, [7; 16]);
            assert_eq!(*offset, 4);
            assert_eq!(*len, 8);
        }
        _ => panic!("expected blob slice"),
    }
}
