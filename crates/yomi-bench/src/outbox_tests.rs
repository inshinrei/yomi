use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{
    OutboxConfig, OutboxEntryMeta, OutboxWorker, failure_decision, park_decision, retry_delay_ms,
};
use yomi_storage::OutboxState;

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

#[test]
fn backoff_and_failure_decision_allocate_nothing() {
    let cfg = OutboxConfig::DEFAULT;
    let state = OutboxState {
        seq_id: 1,
        target_kind: 1,
        target_local: 1,
        waiting_kind: None,
        waiting_local: None,
        created_at_ms: 11,
        lease_until_ms: 30_011,
        next_retry_at_ms: 11,
        attempts: 0,
        status: 1,
        claimable: false,
        op_kind: 1,
        lease_gen: 1,
        failed_at_ms: 0,
    };
    let target = EntityKey {
        kind: EntityKind(1),
        local_raw: 9,
    };
    let guard = NoAllocGuard::new();
    for _ in 0..100 {
        assert_eq!(retry_delay_ms(cfg, 1, 0), 1_000);
        assert_eq!(retry_delay_ms(cfg, 3, 250), 4_250);
        let retry = failure_decision(cfg, state, true, true, Some(5_000), 11, 0);
        assert_eq!(retry.next_retry_at_ms, 5_011);
        let permanent = failure_decision(cfg, state, false, false, None, 11, 0);
        assert_eq!(permanent.status, 3);
        let offline = failure_decision(cfg, state, true, false, None, 11, 0);
        assert_eq!(offline.status, 0);
        assert_eq!(offline.attempts, 0);
        let park = park_decision(1, 1, target, false);
        assert_eq!(park.waiting_local, Some(9));
        let requeue = park_decision(1, 1, target, true);
        assert_eq!(requeue.waiting_kind, None);
        assert!(yomi_outbox::skip_create(1, true));
        assert!(!yomi_outbox::skip_create(2, true));
        assert!(!yomi_outbox::skip_create(1, false));
    }
    drop(guard);
}
