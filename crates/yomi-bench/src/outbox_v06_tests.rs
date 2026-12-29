#![cfg(not(target_arch = "wasm32"))]

use yomi_id::{EncodeLease, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_storage::StoragePort;

use super::outbox_v03_support::{CHAT, ChatCodec, key, migrated, scratch};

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
        body.complete_ack(seq, lease_gen, Some("ok"))?;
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
