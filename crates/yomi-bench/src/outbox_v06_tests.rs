#![cfg(not(target_arch = "wasm32"))]

use std::cell::Cell;
use std::rc::Rc;

use yomi_apple::NativeStore;
use yomi_id::{EncodeLease, LocalId, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_storage::{
    DurabilityMode, IdRow, IdWrite, LEASE_ACK_SQL, LeaseWrite, Migration, OutboxClaim, OutboxFail,
    OutboxInsert, OutboxPark, OutboxRow, OutboxState, RemoteKey, StorageError, StoragePort,
    StorageTx, StoreRead,
};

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

#[test]
fn wire_req_id_stays_put_across_retry_recovery_and_collapse() {
    let path = scratch("v06-req");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let dropped = edge.mint_local::<()>(CHAT);
    let winner = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(1, key(CHAT, dropped.raw()), &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, dropped.raw()), 1, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let first = encode(&mut store, &mut worker, &mut edge, seq, &payload, 11);
    let EncodeLease::Ready(wire) = first else {
        panic!("first {first:?}");
    };
    let req = LocalId::<()>::from_raw(dropped.raw()).to_req_id();
    assert!(wire.starts_with(req.as_bytes()));
    let retry = encode(&mut store, &mut worker, &mut edge, seq, &payload, 50_000);
    let EncodeLease::Ready(again) = retry else {
        panic!("retry {retry:?}");
    };
    assert!(again.starts_with(req.as_bytes()));
    let update = LocalPayload::encode(2, key(CHAT, dropped.raw()), &[]).unwrap();
    let update_seq = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(tx, key(CHAT, dropped.raw()), 2, &update, 51_000)
        })
        .unwrap();
    let held = encode(
        &mut store,
        &mut worker,
        &mut edge,
        update_seq,
        &update,
        51_000,
    );
    let EncodeLease::Ready(held_wire) = held else {
        panic!("hold {held:?}");
    };
    assert!(held_wire.starts_with(req.as_bytes()));
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 52_000, |body| {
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
    let skipped = encode(&mut store, &mut worker, &mut edge, seq, &payload, 90_000);
    assert_eq!(skipped, EncodeLease::Acked);
    let after = encode(
        &mut store,
        &mut worker,
        &mut edge,
        update_seq,
        &update,
        90_000,
    );
    let EncodeLease::Ready(collapsed) = after else {
        panic!("collapse {after:?}");
    };
    assert!(collapsed.starts_with(req.as_bytes()));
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
    store
        .write_tx(|tx| {
            worker.claim_next(tx, 11, true)?;
            Ok(())
        })
        .unwrap();
    let reads = Rc::new(Cell::new(0));
    let mut counted = CountStore {
        store: &mut store,
        reads: Rc::clone(&reads),
    };
    let encoded = yomi_outbox::edge_commit(&mut counted, &mut worker, &mut edge, 50_000, |body| {
        body.encode_claimed::<ChatCodec>(seq, 1, &payload)
    })
    .unwrap();
    assert!(matches!(encoded, EncodeLease::Ready(_)));
    assert_eq!(reads.get(), 1);
    let _ = LEASE_ACK_SQL;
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
        body.encode_claimed::<ChatCodec>(seq, claimed.2, payload)
    })
    .unwrap()
}

struct CountStore<'a> {
    store: &'a mut NativeStore,
    reads: Rc<Cell<u32>>,
}

struct CountTx<'a> {
    tx: &'a mut dyn StorageTx,
    reads: Rc<Cell<u32>>,
}

impl StoragePort for CountStore<'_> {
    fn durability_mode(&self) -> DurabilityMode {
        self.store.durability_mode()
    }
    fn run_migrations(&mut self, current: u32, steps: &[Migration]) -> Result<(), StorageError> {
        self.store.run_migrations(current, steps)
    }
    fn write_tx<R>(
        &mut self,
        body: impl FnOnce(&mut dyn StorageTx) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let reads = Rc::clone(&self.reads);
        self.store.write_tx(|tx| body(&mut CountTx { tx, reads }))
    }
    fn read_tx<R>(
        &self,
        body: impl FnOnce(&dyn StoreRead) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        self.store.read_tx(body)
    }
    fn quiesce(&mut self, deadline_ms: u64) -> Result<(), StorageError> {
        self.store.quiesce(deadline_ms)
    }
}

impl IdWrite for CountTx<'_> {
    fn insert_id(&mut self, row: &IdRow) -> Result<(), StorageError> {
        self.tx.insert_id(row)
    }
    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        self.tx.delete_id(kind, local)
    }
    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError> {
        self.tx.id_by_local(kind, local)
    }
    fn id_by_remote(&mut self, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        self.tx.id_by_remote(key)
    }
    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), StorageError> {
        self.tx.insert_alias(kind, dropped, winner)
    }
    fn alias_winner(&mut self, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError> {
        self.tx.alias_winner(kind, dropped)
    }
    fn retarget_alias(&mut self, kind: u16, from: u64, to: u64) -> Result<(), StorageError> {
        self.tx.retarget_alias(kind, from, to)
    }
    fn id_high_water(&mut self) -> Result<u64, StorageError> {
        self.tx.id_high_water()
    }
    fn alias_count(&mut self) -> Result<u64, StorageError> {
        self.tx.alias_count()
    }
    fn note_local(&mut self, local: u64) -> Result<(), StorageError> {
        self.tx.note_local(local)
    }
    fn scoped_children(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<Vec<(u16, u64, i64)>, StorageError> {
        self.tx.scoped_children(parent_kind, parent_local)
    }
    fn rewrite_outbox_local(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError> {
        self.tx.rewrite_outbox_local(kind, dropped, winner)
    }
    fn evict_alias(&mut self) -> Result<(), StorageError> {
        self.tx.evict_alias()
    }
}

impl StorageTx for CountTx<'_> {
    fn put_entity(&mut self, kind: u16, local: u64, bytes: &[u8]) -> Result<(), StorageError> {
        self.tx.put_entity(kind, local, bytes)
    }
    fn entity_bytes(&mut self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.tx.entity_bytes(kind, local)
    }
    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        self.tx.insert_outbox(row)
    }
    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        self.tx.outbox_row(seq_id)
    }
    fn outbox_state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        self.tx.outbox_state(seq_id)
    }
    fn claim_outbox(
        &mut self,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError> {
        self.tx.claim_outbox(now_ms, lease_ms)
    }
    fn fail_outbox(&mut self, fail: &OutboxFail) -> Result<LeaseWrite, StorageError> {
        self.tx.fail_outbox(fail)
    }
    fn park_outbox(&mut self, park: &OutboxPark) -> Result<LeaseWrite, StorageError> {
        self.tx.park_outbox(park)
    }
    fn wake_outbox(
        &mut self,
        waiting_kind: u16,
        waiting_local: u64,
    ) -> Result<usize, StorageError> {
        self.tx.wake_outbox(waiting_kind, waiting_local)
    }
    fn prune_outbox_dead_letter(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError> {
        self.tx
            .prune_outbox_dead_letter(now_ms, max_age_ms, max_rows)
    }
    fn ack_marker(&mut self, kind: u16, local: u64) -> Result<Option<String>, StorageError> {
        self.tx.ack_marker(kind, local)
    }
    fn put_ack_marker(&mut self, kind: u16, local: u64, marker: &str) -> Result<(), StorageError> {
        self.tx.put_ack_marker(kind, local, marker)
    }
    fn complete_outbox(&mut self, seq_id: u64, lease_gen: u64) -> Result<LeaseWrite, StorageError> {
        self.tx.complete_outbox(seq_id, lease_gen)
    }
    fn lease_ack(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
    ) -> Result<yomi_storage::LeaseAck, StorageError> {
        self.reads.set(self.reads.get().saturating_add(1));
        self.tx.lease_ack(seq_id, lease_gen)
    }
    fn target_acked(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        self.tx.target_acked(kind, local)
    }
    fn canonical_local(&mut self, kind: u16, local: u64) -> Result<u64, StorageError> {
        self.tx.canonical_local(kind, local)
    }
    fn retarget_ack_marker(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError> {
        self.tx.retarget_ack_marker(kind, dropped, winner)
    }
}
