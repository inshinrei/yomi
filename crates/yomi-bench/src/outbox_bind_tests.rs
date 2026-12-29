#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{
    BindOutcome, CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKey, EntityKind, IdMap,
    LocalId, LocalPayload,
};
use yomi_outbox::{
    BindAsk, EncodeLease, IdCtx, OutboxWorker, bind_and_persist, resolve_and_persist,
};
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

const CHAT: EntityKind = EntityKind(1);
const MSG: EntityKind = EntityKind(2);

struct ChatCodec;

impl CodecBoundary for ChatCodec {
    type DomainPayload = LocalPayload;
    type WireBytes = Vec<u8>;

    fn encode_outbound(
        cap: &CodecCap,
        ids: &IdMap,
        payload: &Self::DomainPayload,
    ) -> Result<Self::WireBytes, EncodeWait> {
        let (_, _, keys) = LocalPayload::decode(payload.as_bytes()).unwrap();
        for key in keys {
            ids.require_remote(cap, key.kind, LocalId::<()>::from_raw(key.local_raw))?;
        }
        Ok(payload.as_bytes().to_vec())
    }

    fn decode_inbound(
        _cap: &CodecCap,
        _ids: &mut IdMap,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let (op, target, keys) = LocalPayload::decode(raw)?;
        LocalPayload::encode(op, target, &keys)
    }
}

fn key(kind: EntityKind, local: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: local,
    }
}

fn encode(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    cap: &CodecCap,
    ids: &mut IdMap,
    seq: u64,
    payload: &LocalPayload,
    now_ms: u64,
) -> EncodeLease<Vec<u8>> {
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, now_ms, true)?.unwrap();
            assert_eq!(claimed.0.seq_id(), seq);
            let mut ctx = IdCtx { cap, ids };
            worker.encode_claimed::<ChatCodec>(tx, &mut ctx, seq, claimed.2, payload, now_ms)
        })
        .unwrap()
}

#[test]
fn crash_before_commit_leaves_bind_and_map_unapplied() {
    let path = scratch("codec-crash");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let chat = ids.mint_local::<()>(CHAT);
    let send_payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let send = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &send_payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let parked = encode(
        &mut store,
        &mut worker,
        &cap,
        &mut ids,
        send,
        &send_payload,
        11,
    );
    assert_eq!(parked, EncodeLease::Parked);
    let mut stage = IdMap::new();
    stage.restore_high_water(&cap, chat.raw());
    let outcome = stage.bind_or_collapse(&cap, CHAT, chat, cap.remote_i64::<()>(70), |id, _| id);
    store
        .crash_before_commit(|tx| {
            yomi_outbox::persist_outcome(&mut worker, tx, &cap, &stage, CHAT, outcome, 12)?;
            Ok(())
        })
        .unwrap();
    drop(store);
    let store = migrated(&path);
    assert!(ids.require_remote(&cap, CHAT, chat).is_err());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(send))
            .unwrap()
            .unwrap()
            .status,
        2
    );
}

#[test]
fn persist_rollback_leaves_memory_and_storage_unbound() {
    let path = scratch("codec-rollback");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let chat = ids.mint_local::<()>(CHAT);
    let err = store.write_tx(|tx| -> Result<(), yomi_storage::StorageError> {
        let mut stage = IdMap::new();
        stage.restore_high_water(&cap, chat.raw());
        let outcome =
            stage.bind_or_collapse(&cap, CHAT, chat, cap.remote_i64::<()>(70), |id, _| id);
        yomi_outbox::persist_outcome(
            &mut OutboxWorker::with_defaults(),
            tx,
            &cap,
            &stage,
            CHAT,
            outcome,
            10,
        )?;
        Err(yomi_storage::StorageError::Constraint)
    });
    assert!(err.is_err());
    assert!(ids.require_remote(&cap, CHAT, chat).is_err());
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
    let cap = CodecCap::new();
    let mut warm = IdMap::new();
    let holder = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind_and_persist(
        &mut store,
        &mut worker,
        &mut IdCtx {
            cap: &cap,
            ids: &mut warm,
        },
        BindAsk {
            kind: CHAT,
            optimistic: holder,
            remote: cap.remote_i64::<()>(5),
            prefer_visible: |id, _| id,
            now_ms: 10,
        },
    )
    .unwrap();
    let mut cold = IdMap::new();
    cold.restore_high_water(&cap, holder.raw());
    let optimistic = cold.mint_local::<()>(CHAT);
    let outcome = bind_and_persist(
        &mut store,
        &mut worker,
        &mut IdCtx {
            cap: &cap,
            ids: &mut cold,
        },
        BindAsk {
            kind: CHAT,
            optimistic,
            remote: cap.remote_i64::<()>(5),
            prefer_visible: |_, holder| holder,
            now_ms: 11,
        },
    )
    .unwrap();
    assert_eq!(
        outcome,
        BindOutcome::Collapsed {
            winner: holder,
            dropped: optimistic
        }
    );
    assert_eq!(cold.canonical(CHAT, optimistic), holder);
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
    let cap = CodecCap::new();
    let mut warm = IdMap::new();
    let holder = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind_and_persist(
        &mut store,
        &mut worker,
        &mut IdCtx {
            cap: &cap,
            ids: &mut warm,
        },
        BindAsk {
            kind: CHAT,
            optimistic: holder,
            remote: cap.remote_i64::<()>(9),
            prefer_visible: |id, _| id,
            now_ms: 10,
        },
    )
    .unwrap();
    let mut cold = IdMap::new();
    let outcome = resolve_and_persist(
        &mut store,
        &mut worker,
        &mut IdCtx {
            cap: &cap,
            ids: &mut cold,
        },
        CHAT,
        cap.remote_i64::<()>(9),
        11,
    )
    .unwrap();
    assert_eq!(outcome, BindOutcome::Existing(holder));
}

#[test]
fn restart_does_not_reissue_persisted_locals() {
    let path = scratch("codec-high-water");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let chat = ids.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind_and_persist(
        &mut store,
        &mut worker,
        &mut IdCtx {
            cap: &cap,
            ids: &mut ids,
        },
        BindAsk {
            kind: CHAT,
            optimistic: chat,
            remote: cap.remote_i64::<()>(3),
            prefer_visible: |id, _| id,
            now_ms: 10,
        },
    )
    .unwrap();
    store.quiesce(1_000).unwrap();
    let store = migrated(&path);
    let mut cold = IdMap::new();
    let high = store.read_tx(|rx| rx.id_high_water()).unwrap();
    cold.restore_high_water(&cap, high);
    let next = cold.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
}

#[test]
fn unissued_bind_persists_nothing() {
    let path = scratch("codec-unissued");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let ghost = LocalId::<()>::from_raw(9);
    let mut worker = OutboxWorker::with_defaults();
    let outcome = bind_and_persist(
        &mut store,
        &mut worker,
        &mut IdCtx {
            cap: &cap,
            ids: &mut ids,
        },
        BindAsk {
            kind: CHAT,
            optimistic: ghost,
            remote: cap.remote_i64::<()>(1),
            prefer_visible: |id, _| id,
            now_ms: 10,
        },
    )
    .unwrap();
    assert_eq!(outcome, BindOutcome::Existing(ghost));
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
                payload: b"p",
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
