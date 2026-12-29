use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_outbox::{LeaseOutcome, OutboxWorker};
use yomi_storage::{IdRow, IdWrite, OutboxInsert, RemoteShape, StorageTx};

use crate::outbox_mem::MemOutbox;

const CHAT: u16 = 1;
const MSG: u16 = 2;

fn key(kind: u16, local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(kind),
        local_raw: local,
    }
}

fn int_row(kind: u16, local: u64, remote: i64) -> IdRow {
    IdRow {
        kind,
        local,
        shape: RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: remote,
        remote_text: String::new(),
    }
}

fn enqueue(tx: &mut dyn StorageTx, kind: u16, local: u64, now_ms: u64) -> u64 {
    let payload = LocalPayload::encode(1, key(kind, local), &[]).unwrap();
    OutboxWorker::enqueue_in_tx(tx, key(kind, local), 1, &payload, now_ms).unwrap()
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

fn persist_and_wake(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    row: &IdRow,
    now_ms: u64,
) -> usize {
    tx.note_local(row.local).unwrap();
    let mut edge = yomi_id::IdEdge::new();
    let mut waits = yomi_outbox::OutboxWaits::new(worker, tx, now_ms);
    edge.restore(&mut waits).unwrap();
    let remote = edge.remote_i64::<()>(row.remote_int);
    let (_outcome, ticket) = edge
        .bind_in_tx(
            &mut waits,
            yomi_id::BindAsk {
                kind: EntityKind(row.kind),
                optimistic: yomi_id::LocalId::<()>::from_raw(row.local),
                remote,
                prefer_visible: |id, _| id,
            },
        )
        .unwrap();
    edge.commit(ticket);
    1
}

fn persist_collapse(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    winner: &IdRow,
    dropped: EntityKey,
    now_ms: u64,
) -> usize {
    tx.note_local(winner.local).unwrap();
    tx.note_local(dropped.local_raw).unwrap();
    let mut edge = yomi_id::IdEdge::new();
    let mut waits = yomi_outbox::OutboxWaits::new(worker, tx, now_ms);
    edge.restore(&mut waits).unwrap();
    let remote = edge.remote_i64::<()>(winner.remote_int);
    let (_first, ticket) = edge
        .bind_in_tx(
            &mut waits,
            yomi_id::BindAsk {
                kind: EntityKind(winner.kind),
                optimistic: yomi_id::LocalId::<()>::from_raw(winner.local),
                remote: remote.clone(),
                prefer_visible: |id, _| id,
            },
        )
        .unwrap();
    edge.commit(ticket);
    let (outcome, ticket) = edge
        .bind_in_tx(
            &mut waits,
            yomi_id::BindAsk {
                kind: dropped.kind,
                optimistic: yomi_id::LocalId::<()>::from_raw(dropped.local_raw),
                remote,
                prefer_visible: |_, holder| holder,
            },
        )
        .unwrap();
    edge.commit(ticket);
    assert!(matches!(outcome, yomi_id::BindOutcome::Collapsed { .. }));
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_chat_then_message_parks_until_bind_with_zero_attempts() {
        let mut store = MemOutbox::default();
        let chat = 1u64;
        let message = 1u64;
        let chat_key = key(CHAT, chat);
        let create = enqueue(&mut store, CHAT, chat, 10);
        let send = enqueue(&mut store, MSG, message, 11);
        let mut worker = OutboxWorker::with_defaults();

        let (create_seq, _create_gen) = claim(&mut worker, &mut store, 11);
        assert_eq!(create_seq, create);

        let (send_seq, send_gen) = claim(&mut worker, &mut store, 11);
        assert_eq!(send_seq, send);
        assert_eq!(
            worker
                .park_waiting_remote(&mut store, send, send_gen, chat_key, 11)
                .unwrap(),
            LeaseOutcome::Applied
        );
        assert_eq!(store.status(send), Some(2));
        assert_eq!(store.attempts(send), Some(0));
        assert_eq!(store.waiting_on(send), Some((CHAT, chat)));
        assert!(worker.claim_next(&mut store, 12, true).unwrap().is_none());

        persist_and_wake(&mut worker, &mut store, &int_row(CHAT, chat, 70), 12);
        assert_eq!(store.status(send), Some(0));
        assert_eq!(store.claimable(send), Some(true));
        assert_eq!(store.waiting_on(send), None);
        assert_eq!(store.attempts(send), Some(0));

        let (again, _) = claim(&mut worker, &mut store, 12);
        assert_eq!(again, send);
        assert_eq!(store.attempts(send), Some(0));
    }

    #[test]
    fn bind_between_encode_and_park_requeues_instead_of_sleeping() {
        let mut store = MemOutbox::default();
        let seq = enqueue_raw(&mut store, 1, 10);
        let mut worker = OutboxWorker::with_defaults();
        let (_, lease_gen) = claim(&mut worker, &mut store, 10);
        store.insert_id(&int_row(CHAT, 9, 90)).unwrap();
        assert_eq!(
            worker
                .park_waiting_remote(&mut store, seq, lease_gen, key(CHAT, 9), 10)
                .unwrap(),
            LeaseOutcome::Applied
        );
        assert_eq!(store.status(seq), Some(0));
        assert_eq!(store.claimable(seq), Some(true));
        assert_eq!(store.attempts(seq), Some(0));
        let (again, _) = claim(&mut worker, &mut store, 10);
        assert_eq!(again, seq);
    }

    #[test]
    fn stale_park_changes_zero_rows() {
        let mut store = MemOutbox::default();
        let seq = enqueue_raw(&mut store, 1, 0);
        let mut first = OutboxWorker::with_defaults();
        let (_, lease_gen1) = claim(&mut first, &mut store, 0);
        let mut second = OutboxWorker::with_defaults();
        let (_, lease_gen2) = claim(&mut second, &mut store, 30_000);
        assert_ne!(lease_gen1, lease_gen2);
        assert_eq!(
            first
                .park_waiting_remote(&mut store, seq, lease_gen1, key(CHAT, 9), 30_000)
                .unwrap(),
            LeaseOutcome::Stale
        );
        assert_eq!(store.status(seq), Some(1));
        assert_eq!(store.lease_gen(seq), Some(lease_gen2));
        assert_eq!(store.attempts(seq), Some(0));
    }

    #[test]
    fn collapsed_bind_wakes_waiters_on_the_dropped_local() {
        let mut store = MemOutbox::default();
        let dropped = enqueue_raw(&mut store, 1, 10);
        let winner_wait = enqueue_raw(&mut store, 2, 11);
        let mut worker = OutboxWorker::with_defaults();
        let (_, dropped_gen) = claim(&mut worker, &mut store, 11);
        worker
            .park_waiting_remote(&mut store, dropped, dropped_gen, key(CHAT, 4), 11)
            .unwrap();
        let (_, winner_gen) = claim(&mut worker, &mut store, 11);
        worker
            .park_waiting_remote(&mut store, winner_wait, winner_gen, key(CHAT, 5), 11)
            .unwrap();
        let woke = persist_collapse(
            &mut worker,
            &mut store,
            &int_row(CHAT, 5, 40),
            key(CHAT, 4),
            12,
        );
        assert_eq!(woke, 2);
        assert_eq!(store.status(dropped), Some(0));
        assert_eq!(store.status(winner_wait), Some(0));
        assert_eq!(store.attempts(dropped), Some(0));
    }

    #[test]
    fn unrelated_waiters_and_other_leases_stay_put() {
        let mut store = MemOutbox::default();
        let parked = enqueue_raw(&mut store, 1, 10);
        let other_wait = enqueue_raw(&mut store, 2, 11);
        let leased = enqueue_raw(&mut store, 3, 12);
        let mut worker = OutboxWorker::with_defaults();
        let (_, parked_gen) = claim(&mut worker, &mut store, 12);
        worker
            .park_waiting_remote(&mut store, parked, parked_gen, key(CHAT, 8), 12)
            .unwrap();
        let (_, other_gen) = claim(&mut worker, &mut store, 12);
        worker
            .park_waiting_remote(&mut store, other_wait, other_gen, key(CHAT, 9), 12)
            .unwrap();
        let (_, leased_gen) = claim(&mut worker, &mut store, 12);
        persist_and_wake(&mut worker, &mut store, &int_row(CHAT, 8, 80), 13);
        assert_eq!(store.status(parked), Some(0));
        assert_eq!(store.status(other_wait), Some(2));
        assert_eq!(store.status(leased), Some(1));
        assert_eq!(store.lease_gen(leased), Some(leased_gen));
    }

    #[test]
    fn woken_rows_keep_strict_created_order() {
        let mut store = MemOutbox::default();
        let older = enqueue_raw(&mut store, 1, 10);
        let newer = enqueue_raw(&mut store, 2, 20);
        let ready = enqueue_raw(&mut store, 3, 15);
        let mut worker = OutboxWorker::with_defaults();
        let (_, older_gen) = claim(&mut worker, &mut store, 20);
        worker
            .park_waiting_remote(&mut store, older, older_gen, key(CHAT, 1), 20)
            .unwrap();
        let (ready_seq, _ready_gen) = claim(&mut worker, &mut store, 20);
        assert_eq!(ready_seq, ready);
        let (_, newer_gen) = claim(&mut worker, &mut store, 20);
        worker
            .park_waiting_remote(&mut store, newer, newer_gen, key(CHAT, 1), 20)
            .unwrap();
        persist_and_wake(&mut worker, &mut store, &int_row(CHAT, 1, 1), 21);
        let first = worker.claim_next(&mut store, 21, true).unwrap().unwrap();
        let second = worker.claim_next(&mut store, 21, true).unwrap().unwrap();
        assert_eq!(first.0.seq_id(), older);
        assert_eq!(second.0.seq_id(), newer);
        assert_eq!(store.status(ready), Some(1));
    }

    #[test]
    fn self_dependency_parks_without_blocking_other_rows() {
        let mut store = MemOutbox::default();
        let self_wait = enqueue_raw(&mut store, 7, 10);
        let other = enqueue_raw(&mut store, 8, 11);
        let mut worker = OutboxWorker::with_defaults();
        let (_, lease_gen) = claim(&mut worker, &mut store, 11);
        assert_eq!(
            worker
                .park_waiting_remote(&mut store, self_wait, lease_gen, key(CHAT, 7), 11)
                .unwrap(),
            LeaseOutcome::Applied
        );
        let (next, _) = claim(&mut worker, &mut store, 11);
        assert_eq!(next, other);
        persist_and_wake(&mut worker, &mut store, &int_row(CHAT, 7, 7), 12);
        assert_eq!(store.status(self_wait), Some(0));
        assert_eq!(store.claimable(self_wait), Some(true));
    }

    #[test]
    fn park_resolves_a_persisted_alias_to_the_canonical_key() {
        let mut store = MemOutbox::default();
        let seq = enqueue_raw(&mut store, 1, 10);
        let mut worker = OutboxWorker::with_defaults();
        let (_, lease_gen) = claim(&mut worker, &mut store, 10);
        store.insert_alias(CHAT, 3, 4).unwrap();
        store.insert_id(&int_row(CHAT, 4, 40)).unwrap();
        assert_eq!(
            worker
                .park_waiting_remote(&mut store, seq, lease_gen, key(CHAT, 3), 10)
                .unwrap(),
            LeaseOutcome::Applied
        );
        assert_eq!(store.status(seq), Some(0));
        assert_eq!(store.waiting_on(seq), None);
    }

    #[test]
    fn bind_remote_is_the_production_wake_path() {
        let mut store = MemOutbox::default();
        let seq = enqueue_raw(&mut store, 1, 10);
        let mut worker = OutboxWorker::with_defaults();
        let (_, lease_gen) = claim(&mut worker, &mut store, 10);
        worker
            .park_waiting_remote(&mut store, seq, lease_gen, key(CHAT, 3), 10)
            .unwrap();
        let woke = persist_and_wake(&mut worker, &mut store, &int_row(CHAT, 3, 3), 11);
        assert_eq!(woke, 1);
        assert_eq!(store.status(seq), Some(0));
    }
}
