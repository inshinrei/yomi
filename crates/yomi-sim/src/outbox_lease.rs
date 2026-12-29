use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{LeaseOutcome, OutboxConfig, OutboxWorker};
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

fn claim(worker: &mut OutboxWorker, tx: &mut dyn StorageTx, now_ms: u64) -> (u64, u64) {
    let claimed = worker.claim_next(tx, now_ms, true).unwrap().unwrap();
    (claimed.0.seq_id(), claimed.2)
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
        let (seq_id, lease_gen) = claim(&mut worker, &mut store, 10);
        assert_eq!(seq_id, seq);
        worker
            .record_failure(&mut store, seq, lease_gen, true, false, None, 20, 0)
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
    fn stale_failure_does_not_overwrite_a_newer_lease() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 0);
        let mut first = OutboxWorker::with_defaults();
        let (_, lease_gen1) = claim(&mut first, &mut store, 0);
        let mut second = OutboxWorker::with_defaults();
        let (_, lease_gen2) = claim(&mut second, &mut store, 30_000);
        assert_ne!(lease_gen1, lease_gen2);
        assert_eq!(
            first
                .record_failure(&mut store, seq, lease_gen1, true, true, None, 30_000, 0)
                .unwrap(),
            LeaseOutcome::Stale
        );
        assert_eq!(store.status(seq), Some(1));
        assert_eq!(store.attempts(seq), Some(0));
        assert_eq!(store.lease_gen(seq), Some(lease_gen2));
    }

    #[test]
    fn backoff_schedule_is_one_two_four_capped_plus_jitter() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 0);
        let mut worker = OutboxWorker::with_defaults();
        let mut now = 0u64;
        let expect = [1_000u64, 2_000, 4_000, 8_000];
        for (index, delay) in expect.iter().enumerate() {
            let (_, lease_gen) = claim(&mut worker, &mut store, now);
            worker
                .record_failure(&mut store, seq, lease_gen, true, true, None, now, 0)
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
        let (_, lease_gen) = claim(&mut worker, &mut store, now);
        worker
            .record_failure(&mut store, seq, lease_gen, true, true, None, now, 250)
            .unwrap();
        assert_eq!(store.status(seq), Some(3));
    }

    #[test]
    fn retry_after_is_honored_and_capped() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 0);
        let mut worker = OutboxWorker::with_defaults();
        let (_, lease_gen) = claim(&mut worker, &mut store, 0);
        worker
            .record_failure(&mut store, seq, lease_gen, true, true, Some(5_000), 0, 0)
            .unwrap();
        assert_eq!(store.next_retry_at_ms(seq), Some(5_000));
        let (_, lease_gen) = claim(&mut worker, &mut store, 5_000);
        worker
            .record_failure(
                &mut store,
                seq,
                lease_gen,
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
            let (_, lease_gen) = claim(&mut worker, &mut store, now);
            worker
                .record_failure(&mut store, seq, lease_gen, true, true, None, now, 0)
                .unwrap();
            now = store.next_retry_at_ms(seq).unwrap();
        }
        let (_, lease_gen) = claim(&mut worker, &mut store, now);
        worker
            .record_failure(&mut store, seq, lease_gen, true, true, None, now, 0)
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
    fn permanent_error_fails_immediately_even_offline() {
        let mut store = MemOutbox::default();
        let seq = enqueue(&mut store, 1, 0);
        let mut worker = OutboxWorker::with_defaults();
        let (_, lease_gen) = claim(&mut worker, &mut store, 0);
        worker
            .record_failure(&mut store, seq, lease_gen, false, false, None, 0, 0)
            .unwrap();
        assert_eq!(store.status(seq), Some(3));
        assert_eq!(store.attempts(seq), Some(0));
        assert_eq!(store.failed_at_ms(seq), Some(0));
    }

    #[test]
    fn dead_letter_caps_at_two_hundred_without_explicit_prune() {
        let mut store = MemOutbox::default();
        let mut worker = OutboxWorker::with_defaults();
        let mut seq = 0;
        while seq < 201 {
            let id = enqueue_raw(&mut store, seq, seq);
            let (_, lease_gen) = claim(&mut worker, &mut store, seq);
            worker
                .record_failure(&mut store, id, lease_gen, false, true, None, seq, 0)
                .unwrap();
            seq += 1;
        }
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
    fn dead_letter_ages_from_failed_at_not_created_at() {
        let mut store = MemOutbox::default();
        let mut worker = OutboxWorker::with_defaults();
        let id = enqueue_raw(&mut store, 1, 0);
        let (_, lease_gen) = claim(&mut worker, &mut store, 1_000);
        worker
            .record_failure(&mut store, id, lease_gen, false, true, None, 1_000, 0)
            .unwrap();
        let age = OutboxConfig::DEFAULT.dead_letter_max_age_ms;
        assert_eq!(worker.prune_dead_letter(&mut store, age).unwrap(), 0);
        assert_eq!(store.failed_count(), 1);
        assert_eq!(
            worker.prune_dead_letter(&mut store, age + 1_000).unwrap(),
            1
        );
        assert_eq!(store.failed_count(), 0);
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
    }

    #[test]
    fn interleaved_due_rows_keep_created_order() {
        let mut store = MemOutbox::default();
        let mut worker = OutboxWorker::with_defaults();
        let older = enqueue_raw(&mut store, 1, 1);
        let newer = enqueue_raw(&mut store, 2, 2);
        let (_, older_gen) = claim(&mut worker, &mut store, 2);
        worker
            .record_failure(&mut store, older, older_gen, true, true, Some(10_000), 2, 0)
            .unwrap();
        let (_, newer_gen) = claim(&mut worker, &mut store, 2);
        worker
            .record_failure(&mut store, newer, newer_gen, true, true, Some(100), 2, 0)
            .unwrap();
        let claimed = worker.claim_next(&mut store, 2_000, true).unwrap().unwrap();
        assert_eq!(claimed.0.seq_id(), newer);
        let later = worker
            .claim_next(&mut store, 20_000, true)
            .unwrap()
            .unwrap();
        assert_eq!(later.0.seq_id(), older);
    }

    #[test]
    fn starvation_sequence_still_claims_the_older_due_row() {
        let mut store = MemOutbox::default();
        let mut worker = OutboxWorker::with_defaults();
        let mut seq = 0;
        while seq < 111 {
            enqueue_raw(&mut store, seq, seq);
            seq += 1;
        }
        let mut n = 1;
        while n <= 40 {
            let (_, lease_gen) = claim(&mut worker, &mut store, 111);
            worker
                .record_failure(
                    &mut store,
                    n,
                    lease_gen,
                    true,
                    true,
                    Some(1_000_000),
                    111,
                    0,
                )
                .unwrap();
            n += 1;
        }
        let (_, older_gen) = claim(&mut worker, &mut store, 111);
        worker
            .record_failure(&mut store, 41, older_gen, true, true, Some(50), 111, 0)
            .unwrap();
        let mut newer = 42;
        while newer <= 111 {
            let (_, lease_gen) = claim(&mut worker, &mut store, 111);
            worker
                .record_failure(&mut store, newer, lease_gen, true, true, Some(1), 111, 0)
                .unwrap();
            newer += 1;
        }
        let mut saw_older = false;
        let mut claim_n = 0;
        let mut now = 1_200;
        while claim_n < 200 {
            let Some((meta, _, lease_gen)) = worker.claim_next(&mut store, now, true).unwrap()
            else {
                break;
            };
            if meta.seq_id() == 41 {
                saw_older = true;
                break;
            }
            worker
                .record_failure(
                    &mut store,
                    meta.seq_id(),
                    lease_gen,
                    true,
                    true,
                    Some(1),
                    now,
                    0,
                )
                .unwrap();
            now += 1_000;
            claim_n += 1;
        }
        assert!(saw_older);
    }

    #[test]
    fn older_due_row_beyond_the_reconcile_batch_still_wins() {
        let mut store = MemOutbox::default();
        let mut worker = OutboxWorker::with_defaults();
        let mut n = 0;
        while n < 40 {
            let id = enqueue_raw(&mut store, n, n);
            let (_, lease_gen) = claim(&mut worker, &mut store, 40);
            worker
                .record_failure(&mut store, id, lease_gen, true, true, Some(10), 40, 0)
                .unwrap();
            n += 1;
        }
        let ready = enqueue_raw(&mut store, 99, 100);
        let claimed = worker.claim_next(&mut store, 1_040, true).unwrap().unwrap();
        assert_eq!(claimed.0.seq_id(), 1);
        assert_ne!(claimed.0.seq_id(), ready);
    }

    #[test]
    fn clock_going_backwards_does_not_claim_not_due_rows() {
        let mut store = MemOutbox::default();
        let seq = enqueue_raw(&mut store, 1, 100);
        let mut worker = OutboxWorker::with_defaults();
        assert!(worker.claim_next(&mut store, 50, true).unwrap().is_none());
        assert_eq!(store.claimable(seq), Some(false));
        let claimed = worker.claim_next(&mut store, 100, true).unwrap().unwrap();
        assert_eq!(claimed.0.seq_id(), seq);
    }
}
