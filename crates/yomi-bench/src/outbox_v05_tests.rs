#![cfg(not(target_arch = "wasm32"))]

use std::cell::Cell;
use std::rc::Rc;

use yomi_apple::NativeStore;
use yomi_id::{BindOutcome, CodecBoundary, CodecCap, CodecError, EncodeWait, IdDecode};
use yomi_outbox::OutboxWorker;
use yomi_storage::{
    DurabilityMode, IdRow, IdWrite, LeaseWrite, Migration, OutboxClaim, OutboxFail, OutboxInsert,
    OutboxPark, OutboxRow, OutboxState, RemoteKey, StorageError, StoragePort, StorageTx, StoreRead,
};

use super::outbox_v03_support::{
    CHAT, ChatCodec, ack_i64, ack_scoped, bind, bind_scoped, key, migrated, scratch,
};

pub(crate) struct CountStore<'a> {
    pub(crate) store: &'a mut NativeStore,
    pub(crate) reads: Rc<Cell<u32>>,
    pub(crate) calls: Rc<Cell<u32>>,
    pub(crate) parent_aliases: Rc<Cell<u32>>,
}

pub(crate) struct CountTx<'a> {
    tx: &'a mut dyn StorageTx,
    reads: Rc<Cell<u32>>,
    calls: Rc<Cell<u32>>,
    parent_aliases: Rc<Cell<u32>>,
}

impl CountTx<'_> {
    fn note(&self) {
        self.reads.set(self.reads.get().saturating_add(1));
        self.bump();
    }

    fn bump(&self) {
        self.calls.set(self.calls.get().saturating_add(1));
    }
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
        let calls = Rc::clone(&self.calls);
        let parent_aliases = Rc::clone(&self.parent_aliases);
        self.store.write_tx(|tx| {
            body(&mut CountTx {
                tx,
                reads,
                calls,
                parent_aliases,
            })
        })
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
        self.bump();
        self.tx.insert_id(row)
    }
    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        self.bump();
        self.tx.delete_id(kind, local)
    }
    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError> {
        self.note();
        self.tx.id_by_local(kind, local)
    }
    fn id_by_remote(&mut self, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        self.note();
        self.tx.id_by_remote(key)
    }
    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), StorageError> {
        self.bump();
        self.tx.insert_alias(kind, dropped, winner)
    }
    fn alias_winner(&mut self, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError> {
        self.note();
        if kind == CHAT.0 {
            self.parent_aliases
                .set(self.parent_aliases.get().saturating_add(1));
        }
        self.tx.alias_winner(kind, dropped)
    }
    fn retarget_alias(&mut self, kind: u16, from: u64, to: u64) -> Result<(), StorageError> {
        self.bump();
        self.tx.retarget_alias(kind, from, to)
    }
    fn id_high_water(&mut self) -> Result<u64, StorageError> {
        self.bump();
        self.tx.id_high_water()
    }
    fn alias_count(&mut self) -> Result<u64, StorageError> {
        self.bump();
        self.tx.alias_count()
    }
    fn note_local(&mut self, local: u64) -> Result<(), StorageError> {
        self.bump();
        self.tx.note_local(local)
    }
    fn scoped_children(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<Vec<(u16, u64, i64)>, StorageError> {
        self.bump();
        self.tx.scoped_children(parent_kind, parent_local)
    }
    fn rewrite_outbox_local(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError> {
        self.bump();
        self.tx.rewrite_outbox_local(kind, dropped, winner)
    }
    fn evict_alias(&mut self) -> Result<(), StorageError> {
        self.bump();
        self.tx.evict_alias()
    }
}

impl StorageTx for CountTx<'_> {
    fn put_entity(&mut self, kind: u16, local: u64, bytes: &[u8]) -> Result<(), StorageError> {
        self.bump();
        self.tx.put_entity(kind, local, bytes)
    }
    fn entity_bytes(&mut self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError> {
        self.bump();
        self.tx.entity_bytes(kind, local)
    }
    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError> {
        self.bump();
        self.tx.insert_outbox(row)
    }
    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError> {
        self.bump();
        self.tx.outbox_row(seq_id)
    }
    fn outbox_state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        self.bump();
        self.tx.outbox_state(seq_id)
    }
    fn claim_outbox(
        &mut self,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError> {
        self.bump();
        self.tx.claim_outbox(now_ms, lease_ms)
    }
    fn fail_outbox(&mut self, fail: &OutboxFail) -> Result<LeaseWrite, StorageError> {
        self.bump();
        self.tx.fail_outbox(fail)
    }
    fn park_outbox(&mut self, park: &OutboxPark) -> Result<LeaseWrite, StorageError> {
        self.bump();
        self.tx.park_outbox(park)
    }
    fn wake_outbox(
        &mut self,
        waiting_kind: u16,
        waiting_local: u64,
    ) -> Result<usize, StorageError> {
        self.bump();
        self.tx.wake_outbox(waiting_kind, waiting_local)
    }
    fn prune_outbox_dead_letter(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError> {
        self.bump();
        self.tx
            .prune_outbox_dead_letter(now_ms, max_age_ms, max_rows)
    }
    fn put_ack_marker(&mut self, kind: u16, local: u64, marker: &str) -> Result<(), StorageError> {
        self.bump();
        self.tx.put_ack_marker(kind, local, marker)
    }
    fn complete_outbox(&mut self, seq_id: u64, lease_gen: u64) -> Result<LeaseWrite, StorageError> {
        self.bump();
        self.tx.complete_outbox(seq_id, lease_gen)
    }
    fn lease_ack(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
    ) -> Result<Option<yomi_storage::LeaseAck>, StorageError> {
        self.bump();
        self.tx.lease_ack(seq_id, lease_gen)
    }

    fn put_poll_url(&mut self, url: &str) -> Result<(), StorageError> {
        self.bump();
        self.tx.put_poll_url(url)
    }

    fn clear_poll_url(&mut self) -> Result<(), StorageError> {
        self.bump();
        self.tx.clear_poll_url()
    }
}

struct ManyCodec;

impl CodecBoundary for ManyCodec {
    type DomainPayload = u32;
    type WireBytes = Vec<u8>;

    fn encode_outbound(
        _cap: &CodecCap,
        _ids: &yomi_id::IdMap,
        payload: &Self::DomainPayload,
        _target: yomi_id::LocalId<()>,
    ) -> Result<Self::WireBytes, EncodeWait> {
        Ok(payload.to_le_bytes().to_vec())
    }

    fn decode_inbound<D: IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let count = u32::from_le_bytes(raw.try_into().map_err(|_| CodecError::Decode)?);
        for remote in 1..=count {
            let remote = cap.remote_i64::<()>(i64::from(remote));
            match ids
                .resolve_or_mint(cap, CHAT, remote)
                .map_err(|_| CodecError::Decode)?
            {
                BindOutcome::Existing(_)
                | BindOutcome::Minted(_)
                | BindOutcome::Collapsed { .. } => {}
            }
        }
        Ok(count)
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
        ChatCodec::remote_from_ack(cap, ack)
    }

    fn is_create_op(_op_kind: u16) -> bool {
        false
    }
}

fn warm_reads(
    name: &str,
    setup: impl FnOnce(&mut NativeStore, &mut OutboxWorker, &mut yomi_id::IdEdge) -> Vec<u8>,
) -> (u32, u32) {
    let path = scratch(name);
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let raw = setup(&mut store, &mut worker, &mut edge);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let reads = Rc::new(Cell::new(0));
    let mut counted = CountStore {
        store: &mut store,
        reads: Rc::clone(&reads),
        calls: Rc::new(Cell::new(0)),
        parent_aliases: Rc::new(Cell::new(0)),
    };
    yomi_outbox::edge_commit(&mut counted, &mut worker, &mut edge, 12, |body| {
        body.decode::<ChatCodec>(&raw)?;
        Ok(())
    })
    .unwrap();
    let cold = reads.get();
    reads.set(0);
    yomi_outbox::edge_commit(&mut counted, &mut worker, &mut edge, 13, |body| {
        body.decode::<ChatCodec>(&raw)?;
        Ok(())
    })
    .unwrap();
    (cold, reads.get())
}

#[test]
fn warm_integer_resolve_does_no_id_or_alias_reads() {
    let (cold, warm) = warm_reads("warm-int-reads", |store, worker, edge| {
        let chat = edge.mint_local::<()>(CHAT);
        bind(store, worker, edge, CHAT, chat, 70, false).unwrap();
        ack_i64(70).to_vec()
    });
    assert!(cold > 0, "a cold miss must count id or alias reads");
    assert_eq!(warm, 0);
}

#[test]
fn warm_scoped_resolve_does_no_id_or_alias_reads() {
    let (cold, warm) = warm_reads("warm-scoped-reads", |store, worker, edge| {
        let parent = edge.mint_local::<()>(CHAT);
        let child = edge.mint_local::<()>(yomi_id::EntityKind(3));
        bind(store, worker, edge, CHAT, parent, 10, false).unwrap();
        bind_scoped(
            store,
            worker,
            edge,
            (yomi_id::EntityKind(3), child, CHAT, parent.raw(), 9),
        );
        ack_scoped(CHAT, parent.raw(), 9).to_vec()
    });
    assert!(cold > 0, "a cold miss must count id or alias reads");
    assert_eq!(warm, 0);
}

#[test]
fn scoped_miss_reads_the_parent_alias_once() {
    let path = scratch("scoped-miss-alias");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let parent = warm.mint_local::<()>(CHAT);
    let child = warm.mint_local::<()>(yomi_id::EntityKind(3));
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, CHAT, parent, 10, false).unwrap();
    bind_scoped(
        &mut store,
        &mut worker,
        &mut warm,
        (yomi_id::EntityKind(3), child, CHAT, parent.raw(), 9),
    );
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let reads = Rc::new(Cell::new(0));
    let parent_aliases = Rc::new(Cell::new(0));
    let mut counted = CountStore {
        store: &mut store,
        reads: Rc::clone(&reads),
        calls: Rc::new(Cell::new(0)),
        parent_aliases: Rc::clone(&parent_aliases),
    };
    let payload = yomi_outbox::edge_commit(&mut counted, &mut worker, &mut edge, 12, |body| {
        body.decode::<ChatCodec>(&ack_scoped(CHAT, parent.raw(), 9))
    })
    .unwrap();
    assert_eq!(payload.target(), key(yomi_id::EntityKind(3), child.raw()));
    assert_eq!(parent_aliases.get(), 1);

    drop(counted);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let mut counted = CountStore {
        store: &mut store,
        reads: Rc::clone(&reads),
        calls: Rc::new(Cell::new(0)),
        parent_aliases: Rc::clone(&parent_aliases),
    };
    parent_aliases.set(0);
    let minted = yomi_outbox::edge_commit(&mut counted, &mut worker, &mut edge, 13, |body| {
        body.decode::<ChatCodec>(&ack_scoped(CHAT, parent.raw(), 11))
    })
    .unwrap();
    assert_ne!(minted.target().local_raw, child.raw());
    assert_eq!(parent_aliases.get(), 1);
    let row = store
        .read_tx(|rx| rx.id_by_local(yomi_id::EntityKind(3).0, minted.target().local_raw))
        .unwrap()
        .expect("scoped mint must commit");
    assert_eq!(row.parent_local, parent.raw());
    assert_eq!(row.remote_int, 11);
}

#[test]
fn decode_minting_more_than_4096_ids_commits() {
    let path = scratch("mint-4097");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let count = 4_097u32;
    let decoded = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.decode::<ManyCodec>(&count.to_le_bytes())
    })
    .unwrap();
    assert_eq!(decoded, count);
    let row = store
        .read_tx(|rx| rx.id_by_local(CHAT.0, 4_097))
        .unwrap()
        .expect("the 4097th minted local must commit");
    assert_eq!(row.remote_int, 4_097);
}

#[test]
fn ignored_decode_error_rolls_back_storage_and_memory() {
    let path = scratch("ignored-decode");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let err = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.decode::<ChatCodec>(&ack_i64(70))?;
        let failed = body.decode::<ChatCodec>(&[1]);
        assert!(failed.is_err());
        let later = body.decode::<ChatCodec>(&ack_i64(71));
        assert_eq!(later.err(), failed.err());
        Ok(())
    });
    assert!(err.is_err());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, 1))
            .unwrap()
            .is_none()
    );
    assert!(
        edge.ids()
            .require_remote(&CodecCap::new(), CHAT, yomi_id::LocalId::<()>::from_raw(1))
            .is_err()
    );
}
