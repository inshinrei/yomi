use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{OutboxConfig, OutboxWorker};
use yomi_prim::Counter;
use yomi_storage::{OutboxInsert, StorageTx};

use crate::outbox_mem::MemOutbox;

const LEASE_MS: u64 = 30_000;

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(1),
        local_raw: local,
    }
}

fn enqueue(tx: &mut dyn StorageTx, local: u64, now_ms: u64) -> u64 {
    let payload = LocalPayload::encode(1, key(local), &[]).unwrap();
    OutboxWorker::enqueue_in_tx(tx, key(local), 1, &payload, now_ms).unwrap()
}

fn enqueue_raw(tx: &mut dyn StorageTx, local: u64, now_ms: u64) -> u64 {
    tx.insert_outbox(&OutboxInsert {
        target_kind: 1,
        target_local: local,
        op_kind: 1,
        payload: b"p",
        now_ms,
    })
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_period_burns_zero_attempts() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 10);
        let mut worker = OutboxWorker::with_defaults();
        assert!(worker.claim_next(&mut store, 10, false).unwrap().is_none());
        assert_eq!(store.attempts(seq), Some(0));
        let claimed = worker.claim_next(&mut store, 10, true).unwrap().unwrap();
        assert_eq!(claimed.0.seq_id(), seq);
        worker
            .record_failure(&mut store, seq, true, false, None, 20, 0)
            .unwrap();
        assert_eq!(store.attempts(seq), Some(0));
        assert_eq!(store.status(seq), Some(0));
    }

    #[test]
    fn crashed_lease_recovers_exactly_at_thirty_seconds() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 1_000);
        let mut worker = OutboxWorker::with_defaults();
        let claimed = worker.claim_next(&mut store, 1_000, true).unwrap().unwrap();
        assert_eq!(claimed.0.lease_until_ms(), 1_000 + LEASE_MS);
        let mut recovered = OutboxWorker::with_defaults();
        assert!(
            recovered
                .claim_next(&mut store, 1_000 + LEASE_MS - 1, true)
                .unwrap()
                .is_none()
        );
        let again = recovered
            .claim_next(&mut store, 1_000 + LEASE_MS, true)
            .unwrap()
            .unwrap();
        assert_eq!(again.0.seq_id(), seq);
        assert_eq!(again.0.attempts(), 0);
    }

    #[test]
    fn backoff_schedule_is_one_two_four_capped_plus_jitter() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 0);
        let mut worker = OutboxWorker::with_defaults();
        let mut now = 0u64;
        let expect = [1_000u64, 2_000, 4_000, 8_000];
        for (index, delay) in expect.iter().enumerate() {
            worker.claim_next(&mut store, now, true).unwrap().unwrap();
            worker
                .record_failure(&mut store, seq, true, true, None, now, 0)
                .unwrap();
            assert_eq!(store.attempts(seq), Some((index as u8) + 1));
            assert_eq!(store.next_retry_at_ms(seq), Some(now + delay));
            assert!(
                worker
                    .claim_next(&mut store, now + delay - 1, true)
                    .unwrap()
                    .is_none()
            );
            now += delay;
        }
        worker.claim_next(&mut store, now, true).unwrap().unwrap();
        worker
            .record_failure(&mut store, seq, true, true, None, now, 250)
            .unwrap();
        assert_eq!(store.status(seq), Some(3));
    }

    #[test]
    fn retry_after_is_honored_and_capped() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 0);
        let mut worker = OutboxWorker::with_defaults();
        worker.claim_next(&mut store, 0, true).unwrap().unwrap();
        worker
            .record_failure(&mut store, seq, true, true, Some(5_000), 0, 0)
            .unwrap();
        assert_eq!(store.next_retry_at_ms(seq), Some(5_000));
        worker.claim_next(&mut store, 5_000, true).unwrap().unwrap();
        worker
            .record_failure(
                &mut store,
                seq,
                true,
                true,
                Some(yomi_outbox::RETRY_AFTER_CAP_MS + 50),
                5_000,
                0,
            )
            .unwrap();
        assert_eq!(
            store.next_retry_at_ms(seq),
            Some(5_000 + yomi_outbox::RETRY_AFTER_CAP_MS)
        );
    }

    #[test]
    fn five_online_failures_move_to_dead_letter() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 0);
        let mut worker = OutboxWorker::with_defaults();
        let mut now = 0u64;
        for _ in 0..4 {
            worker.claim_next(&mut store, now, true).unwrap().unwrap();
            worker
                .record_failure(&mut store, seq, true, true, None, now, 0)
                .unwrap();
            now = store.next_retry_at_ms(seq).unwrap();
        }
        worker.claim_next(&mut store, now, true).unwrap().unwrap();
        worker
            .record_failure(&mut store, seq, true, true, None, now, 0)
            .unwrap();
        assert_eq!(store.attempts(seq), Some(5));
        assert_eq!(store.status(seq), Some(3));
        assert!(
            worker
                .claim_next(&mut store, now + 1_000_000, true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn permanent_error_fails_immediately() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 0);
        let mut worker = OutboxWorker::with_defaults();
        worker.claim_next(&mut store, 0, true).unwrap().unwrap();
        worker
            .record_failure(&mut store, seq, false, true, None, 0, 0)
            .unwrap();
        assert_eq!(store.status(seq), Some(3));
        assert_eq!(store.attempts(seq), Some(0));
    }

    #[test]
    fn dead_letter_caps_at_two_hundred_and_ages_out_at_ninety_days() {
        let mut store = MemOutbox::default();
        let mut worker = OutboxWorker::with_defaults();
        let mut seq = 0;
        while seq < 201 {
            let id = enqueue_raw(&mut store, seq, seq);
            worker.claim_next(&mut store, seq, true).unwrap().unwrap();
            worker
                .record_failure(&mut store, id, false, true, None, seq, 0)
                .unwrap();
            seq += 1;
        }
        assert_eq!(store.failed_count(), 201);
        let pruned = worker.prune_dead_letter(&mut store, 201).unwrap();
        assert_eq!(pruned, 1);
        assert_eq!(store.failed_count(), 200);
        assert_eq!(worker.count(Counter::DeadLetterPruned), 1);
        let age = OutboxConfig::DEFAULT.dead_letter_max_age_ms;
        let pruned = worker.prune_dead_letter(&mut store, age + 1).unwrap();
        assert_eq!(pruned, 1);
        assert_eq!(store.failed_count(), 199);
        let pruned = worker.prune_dead_letter(&mut store, age + 200).unwrap();
        assert_eq!(store.failed_count(), 0);
        assert!(pruned >= 199);
    }

    #[test]
    fn claim_order_is_created_at_then_seq() {
        let mut store = MemOutbox::default();
        let first = enqueue_raw(&mut store, 1, 50);
        let second = enqueue_raw(&mut store, 2, 40);
        let third = enqueue_raw(&mut store, 3, 40);
        let mut worker = OutboxWorker::with_defaults();
        let a = worker.claim_next(&mut store, 50, true).unwrap().unwrap();
        let b = worker.claim_next(&mut store, 50, true).unwrap().unwrap();
        let c = worker.claim_next(&mut store, 50, true).unwrap().unwrap();
        assert_eq!(a.0.seq_id(), second);
        assert_eq!(b.0.seq_id(), third);
        assert_eq!(c.0.seq_id(), first);
        assert!(a.0.created_at_ms() <= b.0.created_at_ms());
        assert!(b.0.seq_id() < c.0.seq_id() || b.0.created_at_ms() < c.0.created_at_ms());
    }
}
