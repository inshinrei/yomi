#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{
    BindOutcome, CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKey, EntityKind, IdMap,
    LocalId, LocalPayload,
};
use yomi_outbox::{EncodeLease, OutboxWorker, persist_outcome};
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

#[test]
fn create_chat_then_message_encodes_through_codec_and_idmap() {
    let path = scratch("codec-accept");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let chat = ids.mint_local::<()>(CHAT);
    let message = ids.mint_local::<()>(MSG);
    let chat_payload = LocalPayload::encode(1, key(CHAT, chat.raw()), &[]).unwrap();
    let send_payload =
        LocalPayload::encode(2, key(MSG, message.raw()), &[key(CHAT, chat.raw())]).unwrap();
    let create = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, chat.raw()), 1, &chat_payload, 10))
        .unwrap();
    let send = store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(tx, key(MSG, message.raw()), 2, &send_payload, 11)
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            assert_eq!(claimed.0.seq_id(), create);
            Ok(())
        })
        .unwrap();
    let parked = store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            assert_eq!(claimed.0.seq_id(), send);
            let payload = LocalPayload::decode(&claimed.1)
                .map(|(op, target, keys)| LocalPayload::encode(op, target, &keys).unwrap())
                .unwrap();
            worker.encode_claimed::<ChatCodec>(tx, &cap, &mut ids, send, claimed.2, &payload, 11)
        })
        .unwrap();
    assert_eq!(parked, EncodeLease::Parked);
    let state = store.read_tx(|rx| rx.outbox_state(send)).unwrap().unwrap();
    assert_eq!(state.status, 2);
    assert_eq!(state.attempts, 0);
    assert_eq!(state.waiting_local, Some(chat.raw()));

    store
        .write_tx(|tx| {
            let mut next = ids.clone();
            let outcome =
                next.bind_or_collapse(&cap, CHAT, chat, cap.remote_i64::<()>(70), |id, _| id);
            persist_outcome(&mut worker, tx, &cap, &next, CHAT, outcome, 12)?;
            ids = next;
            Ok(())
        })
        .unwrap();
    let woken = store.read_tx(|rx| rx.outbox_state(send)).unwrap().unwrap();
    assert_eq!(woken.status, 0);
    assert!(woken.claimable);
    assert_eq!(woken.attempts, 0);

    let ready = store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 12, true)?.unwrap();
            assert_eq!(claimed.0.seq_id(), send);
            let payload = LocalPayload::decode(&claimed.1)
                .map(|(op, target, keys)| LocalPayload::encode(op, target, &keys).unwrap())
                .unwrap();
            worker.encode_claimed::<ChatCodec>(tx, &cap, &mut ids, send, claimed.2, &payload, 12)
        })
        .unwrap();
    assert!(matches!(ready, EncodeLease::Ready(_)));
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(send))
            .unwrap()
            .unwrap()
            .attempts,
        0
    );
}

#[test]
fn cold_idmap_hydrates_instead_of_requeue_loop() {
    let path = scratch("codec-cold");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let chat = ids.mint_local::<()>(CHAT);
    store
        .write_tx(|tx| {
            let mut next = ids.clone();
            let outcome =
                next.bind_or_collapse(&cap, CHAT, chat, cap.remote_i64::<()>(70), |id, _| id);
            persist_outcome(
                &mut OutboxWorker::with_defaults(),
                tx,
                &cap,
                &next,
                CHAT,
                outcome,
                10,
            )?;
            ids = next;
            Ok(())
        })
        .unwrap();
    let send_payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let send = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &send_payload, 11))
        .unwrap();
    let mut cold = IdMap::new();
    let mut worker = OutboxWorker::with_defaults();
    let encoded = store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.encode_claimed::<ChatCodec>(
                tx,
                &cap,
                &mut cold,
                send,
                claimed.2,
                &send_payload,
                11,
            )
        })
        .unwrap();
    assert!(matches!(encoded, EncodeLease::Ready(_)));
    assert!(cold.require_remote(&cap, CHAT, chat).is_ok());
}

#[test]
fn collapse_alias_survives_reopen() {
    let path = scratch("codec-alias");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let winner = ids.mint_local::<()>(CHAT);
    let dropped = ids.mint_local::<()>(CHAT);
    store
        .write_tx(|tx| {
            let mut next = ids.clone();
            let first =
                next.bind_or_collapse(&cap, CHAT, winner, cap.remote_i64::<()>(5), |id, _| id);
            persist_outcome(
                &mut OutboxWorker::with_defaults(),
                tx,
                &cap,
                &next,
                CHAT,
                first,
                10,
            )?;
            ids = next;
            Ok(())
        })
        .unwrap();
    store
        .write_tx(|tx| {
            let mut next = ids.clone();
            let outcome =
                next.bind_or_collapse(&cap, CHAT, dropped, cap.remote_i64::<()>(5), |_, holder| {
                    holder
                });
            assert_eq!(outcome, BindOutcome::Collapsed { winner, dropped });
            persist_outcome(
                &mut OutboxWorker::with_defaults(),
                tx,
                &cap,
                &next,
                CHAT,
                outcome,
                11,
            )?;
            ids = next;
            Ok(())
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let store = migrated(&path);
    assert_eq!(
        store
            .read_tx(|rx| rx.alias_winner(CHAT.0, dropped.raw()))
            .unwrap(),
        Some(winner.raw())
    );
    let send_payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, dropped.raw())]).unwrap();
    let mut store = store;
    let send = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &send_payload, 12))
        .unwrap();
    let mut cold = IdMap::new();
    let mut worker = OutboxWorker::with_defaults();
    let encoded = store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 12, true)?.unwrap();
            worker.encode_claimed::<ChatCodec>(
                tx,
                &cap,
                &mut cold,
                send,
                claimed.2,
                &send_payload,
                12,
            )
        })
        .unwrap();
    assert!(matches!(encoded, EncodeLease::Ready(_)));
}

#[test]
fn persist_failure_restores_the_cloned_map() {
    let path = scratch("codec-rollback");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let chat = ids.mint_local::<()>(CHAT);
    let before = ids.clone();
    let err = store.write_tx(|tx| -> Result<(), yomi_storage::StorageError> {
        let mut next = ids.clone();
        let outcome = next.bind_or_collapse(&cap, CHAT, chat, cap.remote_i64::<()>(70), |id, _| id);
        persist_outcome(
            &mut OutboxWorker::with_defaults(),
            tx,
            &cap,
            &next,
            CHAT,
            outcome,
            10,
        )?;
        Err(yomi_storage::StorageError::Constraint)
    });
    assert!(err.is_err());
    assert!(ids.require_remote(&cap, CHAT, chat).is_err());
    assert!(before.require_remote(&cap, CHAT, chat).is_err());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn unissued_bind_persists_nothing() {
    let path = scratch("codec-unissued");
    let mut store = migrated(&path);
    let cap = CodecCap::new();
    let mut ids = IdMap::new();
    let ghost = LocalId::<()>::from_raw(9);
    store
        .write_tx(|tx| {
            let outcome =
                ids.bind_or_collapse(&cap, CHAT, ghost, cap.remote_i64::<()>(1), |id, _| id);
            let woke = persist_outcome(
                &mut OutboxWorker::with_defaults(),
                tx,
                &cap,
                &ids,
                CHAT,
                outcome,
                10,
            )?;
            assert_eq!(woke, 0);
            Ok(())
        })
        .unwrap();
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
