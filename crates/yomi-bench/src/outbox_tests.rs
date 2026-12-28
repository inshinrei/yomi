use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{OutboxEntryMeta, OutboxWorker};

use crate::alloc::NoAllocGuard;

#[test]
fn enqueue_validation_and_meta_allocate_nothing() {
    let target = EntityKey {
        kind: EntityKind(1),
        local_raw: 9,
    };
    let payload = LocalPayload::encode(1, target, &[]).unwrap();
    let now = 1_798_500_000_000;
    let guard = NoAllocGuard::new();
    for _ in 0..100 {
        OutboxWorker::check_enqueue(target, 1, &payload).unwrap();
        assert!(OutboxWorker::check_enqueue(target, 2, &payload).is_err());
        let meta = OutboxEntryMeta::pending(1, target, now, 0, now);
        assert_eq!(meta.target(), target);
        assert_eq!(meta.created_at_ms(), now);
        assert_eq!(payload.op_kind(), 1);
        assert_eq!(payload.target(), target);
        assert!(!payload.as_bytes().is_empty());
    }
    drop(guard);
}
