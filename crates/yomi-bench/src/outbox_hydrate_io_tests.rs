#![cfg(not(target_arch = "wasm32"))]

use yomi_apple::NativeStore;
use yomi_id::LocalPayload;
use yomi_outbox::OutboxWorker;
use yomi_storage::{
    DurabilityMode, IdRow, IdWrite, LeaseWrite, Migration, OutboxClaim, OutboxFail, OutboxInsert,
    OutboxPark, OutboxRow, OutboxState, RemoteKey, StorageError, StoragePort, StorageTx, StoreRead,
};

use super::outbox_v03_support::{CHAT, ChatCodec, MSG, key, migrated, scratch};

struct FailLookup<'a> {
    store: &'a mut NativeStore,
}

struct FailTx<'a> {
    tx: &'a mut dyn StorageTx,
}

impl StoragePort for FailLookup<'_> {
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
        self.store.write_tx(|tx| body(&mut FailTx { tx }))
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

impl IdWrite for FailTx<'_> {
    fn insert_id(&mut self, row: &IdRow) -> Result<(), StorageError> {
        self.tx.insert_id(row)
    }
    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        self.tx.delete_id(kind, local)
    }
    fn id_by_local(&mut self, _kind: u16, _local: u64) -> Result<Option<IdRow>, StorageError> {
        Err(StorageError::Io)
    }
    fn id_by_remote(&mut self, _key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        Err(StorageError::Io)
    }
    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), StorageError> {
        self.tx.insert_alias(kind, dropped, winner)
    }
    fn alias_winner(&mut self, _kind: u16, _dropped: u64) -> Result<Option<u64>, StorageError> {
        Err(StorageError::Io)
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

impl StorageTx for FailTx<'_> {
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
    ) -> Result<Option<yomi_storage::LeaseAck>, StorageError> {
        self.tx.lease_ack(seq_id, lease_gen)
    }

    fn put_poll_url(&mut self, url: &str) -> Result<(), StorageError> {
        self.tx.put_poll_url(url)
    }

    fn clear_poll_url(&mut self) -> Result<(), StorageError> {
        self.tx.clear_poll_url()
    }

    fn insert_upload(&mut self, row: &yomi_storage::UploadInsert<'_>) -> Result<u64, StorageError> {
        self.tx.insert_upload(row)
    }

    fn upload_row(
        &mut self,
        upload_id: u64,
    ) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        self.tx.upload_row(upload_id)
    }

    fn active_uploads(&mut self) -> Result<Vec<yomi_storage::UploadRow>, StorageError> {
        self.tx.active_uploads()
    }

    fn ack_upload(
        &mut self,
        upload_id: u64,
        acked_offset: u64,
        upload_url: Option<&str>,
    ) -> Result<(), StorageError> {
        self.tx.ack_upload(upload_id, acked_offset, upload_url)
    }

    fn delete_upload(
        &mut self,
        upload_id: u64,
    ) -> Result<Option<yomi_storage::UploadRow>, StorageError> {
        self.tx.delete_upload(upload_id)
    }

    fn raise_send_barrier(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<(), StorageError> {
        self.tx.raise_send_barrier(parent_kind, parent_local)
    }

    fn clear_send_barrier(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<(), StorageError> {
        self.tx.clear_send_barrier(parent_kind, parent_local)
    }

    fn send_barrier_held(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<bool, StorageError> {
        self.tx.send_barrier_held(parent_kind, parent_local)
    }

    fn upload_count_for_parent(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<u64, StorageError> {
        self.tx.upload_count_for_parent(parent_kind, parent_local)
    }
}

#[test]
fn hydrate_io_error_propagates_and_leaves_the_lease() {
    let path = scratch("hydrate-io");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let lease_gen = store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            Ok(claimed.2)
        })
        .unwrap();
    let before = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert_eq!(before.status, 1);
    assert_eq!(before.attempts, 0);
    assert_eq!(before.lease_gen, lease_gen);

    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let mut failing = FailLookup { store: &mut store };
    let err = yomi_outbox::edge_commit(&mut failing, &mut worker, &mut cold, 12, |body| {
        body.encode_claimed::<ChatCodec>(seq, lease_gen, &payload)?;
        Ok(())
    });
    assert_eq!(err, Err(StorageError::Io));

    let after = store.read_tx(|rx| rx.outbox_state(seq)).unwrap().unwrap();
    assert_eq!(after.status, 1);
    assert_eq!(after.attempts, 0);
    assert_eq!(after.lease_gen, lease_gen);
    assert_eq!(after.waiting_kind, None);
    assert_eq!(after.waiting_local, None);
}

#[test]
fn decode_io_error_returns_io() {
    let path = scratch("decode-io");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.bind_ack::<ChatCodec>(CHAT, chat, &70i64.to_le_bytes(), |id, _| id)?;
        Ok(())
    })
    .unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let mut failing = FailLookup { store: &mut store };
    let err = yomi_outbox::edge_commit(&mut failing, &mut worker, &mut cold, 13, |body| {
        body.decode::<ChatCodec>(&70i64.to_le_bytes())?;
        Ok(())
    });
    assert_eq!(err, Err(StorageError::Io));
}
