use yomi_net::{ApiError, ApiErrorKind, ApiErrorsRing};

use crate::alloc::NoAllocGuard;

#[test]
fn api_errors_ring_push_allocates_nothing_after_init() {
    let mut ring = ApiErrorsRing::new();
    ring.push(ApiError {
        req_id: 1,
        at_ms: 1,
        status: 503,
        kind: ApiErrorKind::Http,
    });
    let guard = NoAllocGuard::new();
    for req_id in 2..200 {
        ring.push(ApiError {
            req_id,
            at_ms: req_id,
            status: 429,
            kind: ApiErrorKind::Http,
        });
    }
    drop(guard);
    assert_eq!(ring.len(), 50);
    assert_eq!(ring.get(0).unwrap().req_id, 150);
    assert_eq!(ring.get(49).unwrap().req_id, 199);
}
