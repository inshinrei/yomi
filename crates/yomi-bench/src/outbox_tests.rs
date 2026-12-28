use yomi_id::{EntityKey, EntityKind, LocalPayload};

use crate::alloc::NoAllocGuard;

#[test]
fn local_payload_getters_allocate_nothing() {
    let target = EntityKey {
        kind: EntityKind(1),
        local_raw: 9,
    };
    let payload = LocalPayload::encode(1, target, &[]).unwrap();
    let guard = NoAllocGuard::new();
    for _ in 0..100 {
        assert_eq!(payload.op_kind(), 1);
        assert_eq!(payload.target(), target);
        assert!(!payload.as_bytes().is_empty());
    }
    drop(guard);
}
