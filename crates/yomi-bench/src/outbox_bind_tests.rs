#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{
    BindOutcome, CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKind, IdEdge, IdMap,
    LocalId,
};
use yomi_outbox::OutboxWorker;

struct AckCodec;

impl CodecBoundary for AckCodec {
    type DomainPayload = ();
    type WireBytes = ();

    fn encode_outbound(
        _cap: &CodecCap,
        _ids: &IdMap,
        _payload: &Self::DomainPayload,
        _target: yomi_id::LocalId<()>,
    ) -> Result<Self::WireBytes, EncodeWait> {
        Ok(())
    }

    fn decode_inbound<D: yomi_id::IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let id = i64::from_le_bytes(raw.try_into().map_err(|_| CodecError::Decode)?);
        let _ = ids
            .resolve_or_mint(cap, CHAT, cap.remote_i64::<()>(id))
            .map_err(|_| CodecError::Decode)?;
        Ok(())
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
        let id = i64::from_le_bytes(ack.try_into().map_err(|_| CodecError::Decode)?);
        Ok(cap.remote_i64(id))
    }

    fn is_create_op(_op_kind: u16) -> bool {
        false
    }
}
use yomi_storage::{
    DurabilityMode, ID_MIGRATIONS, Migration, SCHEMA_VERSION, StorageError, StoragePort, StorageTx,
    StoreRead,
};

struct CrashStore<'a> {
    store: &'a mut NativeStore,
}

impl StoragePort for CrashStore<'_> {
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
        self.store.crash_before_commit(body)?;
        Err(StorageError::Io)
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

const CHAT: EntityKind = EntityKind(1);

fn bind(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    optimistic: LocalId<()>,
    remote: i64,
) -> Result<BindOutcome<()>, yomi_storage::StorageError> {
    yomi_outbox::edge_commit(store, worker, edge, 12, |body| {
        body.bind_ack::<AckCodec>(CHAT, optimistic, &remote.to_le_bytes(), |_, holder| holder)
    })
}

#[test]
fn crash_before_commit_leaves_bind_and_map_unapplied() {
    let path = scratch("codec-crash");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = yomi_id::LocalPayload::encode(
        1,
        yomi_id::EntityKey {
            kind: CHAT,
            local_raw: chat.raw(),
        },
        &[],
    )
    .unwrap();
    store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(
                tx,
                yomi_id::EntityKey {
                    kind: CHAT,
                    local_raw: chat.raw(),
                },
                1,
                &payload,
                10,
            )
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let mut crash = CrashStore { store: &mut store };
    let err = yomi_outbox::edge_commit(&mut crash, &mut worker, &mut edge, 12, |body| {
        body.bind_ack::<AckCodec>(CHAT, chat, &70i64.to_le_bytes(), |id, _| id)?;
        Ok(())
    });
    assert!(err.is_err());
    assert!(
        edge.ids()
            .require_remote(&CodecCap::new(), CHAT, chat)
            .is_err(),
        "memory stayed bound after a crash before commit"
    );
    let next = edge.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
    drop(store);
    let store = migrated(&path);
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn claim_and_bind_share_one_driver_commit() {
    let path = scratch("claim-bind");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = yomi_id::LocalPayload::encode(
        1,
        yomi_id::EntityKey {
            kind: CHAT,
            local_raw: chat.raw(),
        },
        &[],
    )
    .unwrap();
    let seq = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(
                tx,
                yomi_id::EntityKey {
                    kind: CHAT,
                    local_raw: chat.raw(),
                },
                1,
                &payload,
                10,
            )
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 11, |body| {
        let claimed = body
            .with_worker(|worker, tx| worker.claim_next(tx, 11, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        if claimed.0.seq_id() != seq {
            return Err(yomi_id::PersistError::Constraint);
        }
        body.bind_ack::<AckCodec>(CHAT, chat, &70i64.to_le_bytes(), |id, _| id)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .map(|row| row.remote_int),
        Some(70)
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(seq))
            .unwrap()
            .map(|row| row.status),
        Some(1)
    );
}

#[test]
fn persist_rollback_leaves_memory_and_storage_unbound() {
    let path = scratch("codec-rollback");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = yomi_id::LocalPayload::encode(
        1,
        yomi_id::EntityKey {
            kind: CHAT,
            local_raw: chat.raw(),
        },
        &[],
    )
    .unwrap();
    let seq = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(
                tx,
                yomi_id::EntityKey {
                    kind: CHAT,
                    local_raw: chat.raw(),
                },
                1,
                &payload,
                10,
            )
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 10, true)?.unwrap();
            worker.park_waiting_remote(
                tx,
                seq,
                claimed.2,
                yomi_id::EntityKey {
                    kind: CHAT,
                    local_raw: chat.raw(),
                },
            )?;
            Ok(())
        })
        .unwrap();
    let err: Result<(), yomi_storage::StorageError> =
        yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 10, |body| {
            body.bind_ack::<AckCodec>(CHAT, chat, &70i64.to_le_bytes(), |id, _| id)?;
            Err(yomi_id::PersistError::Constraint)
        });
    assert!(err.is_err());
    assert_eq!(edge.take_woke(), 0, "rollback left a wake count");
    let next = edge.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cold_bind_collapses_when_remote_is_only_on_disk() {
    let path = scratch("codec-cold-bind");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let holder = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, holder, 5).unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let optimistic = cold.mint_local::<()>(CHAT);
    let outcome = bind(&mut store, &mut worker, &mut cold, optimistic, 5).unwrap();
    assert_eq!(
        outcome,
        BindOutcome::Collapsed {
            winner: holder,
            dropped: optimistic
        }
    );
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, optimistic.raw()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cold_resolve_or_mint_reuses_the_persisted_holder() {
    let path = scratch("codec-cold-resolve");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let holder = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, holder, 9).unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 11, |body| {
        body.decode::<AckCodec>(&9i64.to_le_bytes())?;
        Ok(())
    })
    .unwrap();
    assert!(
        cold.ids()
            .require_remote(&CodecCap::new(), CHAT, holder)
            .is_ok()
    );
    let _ = holder;
}

#[test]
fn restart_does_not_reissue_persisted_locals() {
    let path = scratch("codec-high-water");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = yomi_id::LocalPayload::encode(
        1,
        yomi_id::EntityKey {
            kind: CHAT,
            local_raw: chat.raw(),
        },
        &[],
    )
    .unwrap();
    store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(
                tx,
                yomi_id::EntityKey {
                    kind: CHAT,
                    local_raw: chat.raw(),
                },
                1,
                &payload,
                10,
            )
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let store = migrated(&path);
    let high = store.read_tx(|rx| rx.id_high_water()).unwrap();
    assert!(high >= chat.raw());
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let next = cold.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
}

#[test]
fn unissued_bind_is_an_error() {
    let path = scratch("codec-unissued");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let ghost = LocalId::<()>::from_raw(9);
    let mut worker = OutboxWorker::with_defaults();
    let err = bind(&mut store, &mut worker, &mut edge, ghost, 1);
    assert!(err.is_err());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, 9))
            .unwrap()
            .is_none()
    );
}

#[test]
fn v4_rows_survive_the_alias_migration() {
    let path = scratch("v4-alias");
    let mut store = NativeStore::open(&path, 4).unwrap();
    store.run_migrations(4, &ID_MIGRATIONS[..4]).unwrap();
    store
        .write_tx(|tx| {
            tx.insert_outbox(&yomi_storage::OutboxInsert {
                target_kind: 1,
                target_local: 1,
                op_kind: 1,
                payload: yomi_id::LocalPayload::encode(
                    1,
                    yomi_id::EntityKey {
                        kind: yomi_id::EntityKind(1),
                        local_raw: 1,
                    },
                    &[],
                )
                .unwrap()
                .as_bytes(),
                now_ms: 11,
            })?;
            Ok(())
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    assert_eq!(store.read_tx(|rx| rx.outbox_count()).unwrap(), 1);
    assert_eq!(store.read_tx(|rx| rx.alias_winner(1, 1)).unwrap(), None);
    assert!(store.read_tx(|rx| rx.id_high_water()).unwrap() >= 1);
}

fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f019-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}
