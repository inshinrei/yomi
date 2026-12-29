use yomi_id::{EncodeLease, EntityKey, EntityKind, LocalId, LocalPayload};
use yomi_outbox::{LeaseOutcome, OutboxWorker};
use yomi_storage::{IdRow, RemoteShape, StoragePort};

use crate::outbox_mem::MemOutbox;

const CHAT: EntityKind = EntityKind(1);

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: CHAT,
        local_raw: local,
    }
}

fn payload(op: u16, local: u64) -> LocalPayload {
    LocalPayload::encode(op, key(local), &[]).unwrap()
}

fn int_row(local: u64, remote: i64) -> IdRow {
    IdRow {
        kind: 1,
        local,
        shape: RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: remote,
        remote_text: String::new(),
    }
}

fn encode_create(
    store: &mut MemOutbox,
    worker: &mut OutboxWorker,
    seq: u64,
    local: u64,
    now_ms: u64,
) -> EncodeLease<String> {
    let mut edge = yomi_outbox::open_edge(store).unwrap();
    yomi_outbox::edge_commit(store, worker, &mut edge, now_ms, |cx| {
        let claimed = cx
            .with_worker(|worker, tx| worker.claim_next(tx, now_ms, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        if claimed.0.seq_id() != seq {
            return Err(yomi_id::PersistError::Constraint);
        }
        assert_eq!(
            LocalId::<()>::from_raw(claimed.0.target().local_raw).to_req_id(),
            LocalId::<()>::from_raw(local).to_req_id()
        );
        cx.encode_claimed::<yomi_id::IntAckCodec>(seq, claimed.2, &())
    })
    .unwrap()
}

#[test]
fn mem_restart_skips_create_when_remote_or_marker_exists() {
    for seed in 0..100 {
        let mut store = MemOutbox::default();
        let local = 9 + (seed % 7);
        let seq = store
            .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(local), 1, &payload(1, local), 11))
            .unwrap();
        let mut worker = OutboxWorker::with_defaults();
        let ready = encode_create(&mut store, &mut worker, seq, local, 11);
        assert_eq!(
            ready,
            EncodeLease::Ready(
                LocalId::<()>::from_raw(local)
                    .to_req_id()
                    .as_str()
                    .to_string()
            ),
            "seed {seed}"
        );
        let persist_remote = seed % 3 != 1;
        let persist_marker = seed % 3 != 0;
        store
            .write_tx(|tx| {
                if persist_remote {
                    tx.insert_id(&int_row(local, 70 + seed as i64))?;
                }
                if persist_marker {
                    tx.put_ack_marker(1, local, "ok")?;
                }
                Ok(())
            })
            .unwrap();
        let mut restarted = store.clone();
        let mut worker = OutboxWorker::with_defaults();
        let again = encode_create(&mut restarted, &mut worker, seq, local, 50_000);
        assert_eq!(again, EncodeLease::Acked, "seed {seed}");
        assert!(
            restarted
                .write_tx(|tx| tx.outbox_row(seq))
                .unwrap()
                .is_none(),
            "seed {seed}"
        );
    }
}

#[test]
fn mem_crash_before_ack_resends_the_same_req_id() {
    let mut store = MemOutbox::default();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 1, &payload(1, 9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let first = encode_create(&mut store, &mut worker, seq, 9, 11);
    assert_eq!(
        first,
        EncodeLease::Ready(LocalId::<()>::from_raw(9).to_req_id().as_str().to_string())
    );
    let claimed_req = LocalId::<()>::from_raw(9).to_req_id();
    let mut restarted = store.clone();
    let mut worker = OutboxWorker::with_defaults();
    let second = encode_create(&mut restarted, &mut worker, seq, 9, 50_000);
    assert_eq!(
        second,
        EncodeLease::Ready(LocalId::<()>::from_raw(9).to_req_id().as_str().to_string())
    );
    assert_eq!(claimed_req, "9");
    assert_eq!(
        restarted
            .write_tx(|tx| tx.outbox_row(seq))
            .unwrap()
            .map(|row| LocalId::<()>::from_raw(row.target_local).to_req_id()),
        Some(claimed_req)
    );
}

#[test]
fn mem_non_create_on_bound_target_still_sends() {
    let mut store = MemOutbox::default();
    store.write_tx(|tx| tx.insert_id(&int_row(9, 70))).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 2, &payload(2, 9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let encoded = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 11, |cx| {
        let claimed = cx
            .with_worker(|worker, tx| worker.claim_next(tx, 11, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        cx.encode_claimed::<yomi_id::IntAckCodec>(seq, claimed.2, &())
    })
    .unwrap();
    assert_eq!(
        encoded,
        EncodeLease::Ready(LocalId::<()>::from_raw(9).to_req_id().as_str().to_string())
    );
}

#[test]
fn mem_stale_complete_ack_changes_zero_rows() {
    let mut store = MemOutbox::default();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 1, &payload(1, 9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 11, true)?.unwrap().2))
        .unwrap();
    let stale = store
        .write_tx(|tx| worker.complete_ack(tx, seq, lease_gen + 1, Some("ok")))
        .unwrap();
    assert_eq!(stale, LeaseOutcome::Stale);
    assert!(store.write_tx(|tx| tx.outbox_row(seq)).unwrap().is_some());
    assert!(store.read_tx(|rx| rx.ack_marker(1, 9)).unwrap().is_none());
}

#[test]
fn mem_complete_ack_keeps_the_marker_after_the_row_is_gone() {
    let mut store = MemOutbox::default();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(9), 1, &payload(1, 9), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.complete_ack(tx, seq, claimed.2, Some("etag"))?;
            Ok(())
        })
        .unwrap();
    assert!(store.write_tx(|tx| tx.outbox_row(seq)).unwrap().is_none());
    assert_eq!(
        store.read_tx(|rx| rx.ack_marker(1, 9)).unwrap().as_deref(),
        Some("etag")
    );
    assert_eq!(worker.in_flight_seq(), 0);
}

#[test]
fn mem_cold_map_follows_alias_to_the_bound_winner() {
    let mut store = MemOutbox::default();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(4), 1, &payload(1, 4), 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?;
            assert_eq!(claimed.unwrap().0.seq_id(), seq);
            tx.insert_id(&int_row(8, 70))?;
            tx.insert_alias(1, 4, 8)?;
            Ok(())
        })
        .unwrap();
    let mut cold = MemOutbox::default();
    cold.clone_from(&store);
    let mut worker = OutboxWorker::with_defaults();
    let encoded = encode_create(&mut cold, &mut worker, seq, 4, 50_000);
    assert_eq!(encoded, EncodeLease::Acked);
}

#[test]
fn mem_marker_moves_onto_an_unbound_winner() {
    let mut store = MemOutbox::default();
    store
        .write_tx(|tx| {
            tx.put_ack_marker(1, 4, "drop")?;
            tx.insert_alias(1, 4, 8)?;
            tx.rewrite_outbox_local(1, 4, 8)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store.read_tx(|rx| rx.ack_marker(1, 8)).unwrap().as_deref(),
        Some("drop")
    );
    assert!(store.read_tx(|rx| rx.ack_marker(1, 4)).unwrap().is_none());
}

#[test]
fn mem_marker_moves_to_the_winner_and_survives_alias_eviction() {
    let mut store = MemOutbox::default();
    store
        .write_tx(|tx| {
            tx.put_ack_marker(1, 4, "drop")?;
            tx.insert_id(&int_row(8, 70))?;
            tx.insert_alias(1, 4, 8)?;
            tx.rewrite_outbox_local(1, 4, 8)?;
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.ack_marker(1, 8)).unwrap().is_none());
    assert!(store.read_tx(|rx| rx.ack_marker(1, 4)).unwrap().is_none());
    store
        .write_tx(|tx| {
            tx.put_ack_marker(1, 8, "win")?;
            tx.rewrite_outbox_local(1, 4, 8)?;
            Ok(())
        })
        .unwrap();
    assert!(store.read_tx(|rx| rx.ack_marker(1, 8)).unwrap().is_none());
    store
        .write_tx(|tx| {
            for n in 0..1_030u64 {
                tx.insert_alias(1, 100 + n, 8)?;
            }
            tx.evict_alias()?;
            Ok(())
        })
        .unwrap();
    assert!(
        store
            .write_tx(|tx| tx.alias_winner(1, 4))
            .unwrap()
            .is_none()
    );
    assert!(store.read_tx(|rx| rx.ack_marker(1, 8)).unwrap().is_none());
}
