#![cfg(not(target_arch = "wasm32"))]

use std::cell::Cell;
use std::rc::Rc;

use yomi_apple::NativeStore;
use yomi_id::{EncodeLease, LocalId, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_storage::StoragePort;

use super::outbox_v03_support::{CHAT, ChatCodec, key, migrated, scratch};
use super::outbox_v05_tests::CountStore;

#[test]
fn bound_create_is_acked_without_ready_bytes() {
    let path = scratch("v06-skip");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(1, key(CHAT, chat.raw()), &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, chat.raw()), 1, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.bind_ack::<ChatCodec>(CHAT, chat, &70i64.to_le_bytes(), |id, _| id)?;
        Ok(())
    })
    .unwrap();
    let encoded = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        let claimed = body
            .with_worker(|worker, tx| worker.claim_next(tx, 12, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        assert_eq!(claimed.0.seq_id(), seq);
        body.encode_claimed::<ChatCodec>(seq, claimed.2, &payload)
    })
    .unwrap();
    assert_eq!(encoded, EncodeLease::Acked);
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_none());
}

#[test]
fn bind_and_complete_ack_commit_together() {
    let path = scratch("v06-commit");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(1, key(CHAT, chat.raw()), &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, chat.raw()), 1, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 11, true)?.unwrap().2))
        .unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.bind_ack::<ChatCodec>(CHAT, chat, &70i64.to_le_bytes(), |id, _| id)?;
        let outcome = body.complete_ack(seq, lease_gen, Some("ok"))?;
        assert_eq!(outcome, yomi_outbox::LeaseOutcome::Applied);
        Ok(())
    })
    .unwrap();
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .is_some()
    );
    assert!(store.read_tx(|rx| rx.outbox_row(seq)).unwrap().is_none());
    store
        .write_tx(|tx| {
            assert_eq!(tx.ack_marker(CHAT.0, chat.raw())?.as_deref(), Some("ok"));
            Ok(())
        })
        .unwrap();
    assert_eq!(worker.in_flight_seq(), 0);
}

#[test]
fn wire_req_id_stays_put_across_retry_recovery_and_collapse() {
    let path = scratch("v06-req");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let dropped = edge.mint_local::<()>(CHAT);
    let winner = edge.mint_local::<()>(CHAT);
    let stored = LocalPayload::encode(1, key(CHAT, dropped.raw()), &[]).unwrap();
    let decoy = LocalPayload::encode(1, key(CHAT, winner.raw()), &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, dropped.raw()), 1, &stored, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let req = LocalId::<()>::from_raw(dropped.raw())
        .to_req_id()
        .as_str()
        .to_string();
    assert_wire(
        encode(&mut store, &mut worker, &mut edge, seq, &decoy, 11),
        &req,
        &decoy,
    );
    let lease_gen = store
        .read_tx(|rx| rx.outbox_state(seq))
        .unwrap()
        .unwrap()
        .lease_gen;
    let failed = store
        .write_tx(|tx| worker.record_failure(tx, seq, lease_gen, true, true, None, 12, 0))
        .unwrap();
    assert_eq!(failed, yomi_outbox::LeaseOutcome::Applied);
    assert_wire(
        encode(&mut store, &mut worker, &mut edge, seq, &decoy, 20_000),
        &req,
        &decoy,
    );
    let update = LocalPayload::encode(2, key(CHAT, dropped.raw()), &[]).unwrap();
    let update_seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, dropped.raw()), 2, &update, 2_100))
        .unwrap();
    assert_wire(
        encode(
            &mut store,
            &mut worker,
            &mut edge,
            update_seq,
            &update,
            2_100,
        ),
        &req,
        &update,
    );
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 2_200, |body| {
        body.bind_ack::<ChatCodec>(CHAT, winner, &5i64.to_le_bytes(), |id, _| id)?;
        body.bind_ack::<ChatCodec>(CHAT, dropped, &5i64.to_le_bytes(), |_, holder| holder)?;
        Ok(())
    })
    .unwrap();
    let row = store
        .read_tx(|rx| rx.outbox_row(update_seq))
        .unwrap()
        .unwrap();
    assert_eq!(row.target_local, dropped.raw());
    let skipped = encode(&mut store, &mut worker, &mut edge, seq, &decoy, 60_000);
    assert_eq!(skipped, EncodeLease::Acked);
    assert_wire(
        encode(
            &mut store,
            &mut worker,
            &mut edge,
            update_seq,
            &update,
            60_000,
        ),
        &req,
        &update,
    );
}

#[test]
fn pre_send_guard_is_one_counted_lookup() {
    let path = scratch("v06-count");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(1, key(CHAT, chat.raw()), &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, chat.raw()), 1, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let lease_gen = store
        .write_tx(|tx| Ok(worker.claim_next(tx, 11, true)?.unwrap().2))
        .unwrap();
    let calls = Rc::new(Cell::new(0));
    let mut counted = CountStore {
        store: &mut store,
        reads: Rc::new(Cell::new(0)),
        calls: Rc::clone(&calls),
        parent_aliases: Rc::new(Cell::new(0)),
    };
    let encoded = yomi_outbox::edge_commit(&mut counted, &mut worker, &mut edge, 50_000, |body| {
        calls.set(0);
        body.encode_claimed::<ChatCodec>(seq, lease_gen, &payload)
    })
    .unwrap();
    assert!(matches!(encoded, EncodeLease::Ready(_)));
    assert_eq!(calls.get(), 1);
}

fn encode(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    edge: &mut yomi_id::IdEdge,
    seq: u64,
    payload: &LocalPayload,
    now_ms: u64,
) -> EncodeLease<Vec<u8>> {
    yomi_outbox::edge_commit(store, worker, edge, now_ms, |body| {
        let claimed = body
            .with_worker(|worker, tx| worker.claim_next(tx, now_ms, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        assert_eq!(claimed.0.seq_id(), seq);
        body.encode_claimed::<ChatCodec>(seq, claimed.2, payload)
    })
    .unwrap()
}

fn assert_wire(encoded: EncodeLease<Vec<u8>>, req: &str, payload: &LocalPayload) {
    let EncodeLease::Ready(wire) = encoded else {
        panic!("wire {encoded:?}");
    };
    let mut expect = req.as_bytes().to_vec();
    expect.push(0);
    expect.extend_from_slice(payload.as_bytes());
    assert_eq!(wire, expect);
}
