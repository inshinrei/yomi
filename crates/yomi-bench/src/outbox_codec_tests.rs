#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{
    BindOutcome, CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKey, EntityKind, IdMap,
    LocalId, LocalPayload,
};
use yomi_outbox::{BindAsk, EncodeLease, IdCtx, OutboxWorker, bind_and_persist};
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
    let state = store.read_tx(|rx| rx.outbox_state(send)).unwrap().unwrap();
    assert_eq!(state.status, 2);
    assert_eq!(state.attempts, 0);
    assert_eq!(state.waiting_local, Some(chat.raw()));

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
            remote: cap.remote_i64::<()>(70),
            prefer_visible: |id, _| id,
            now_ms: 12,
        },
    )
    .unwrap();
    let woken = store.read_tx(|rx| rx.outbox_state(send)).unwrap().unwrap();
    assert_eq!(woken.status, 0);
    assert!(woken.claimable);
    assert_eq!(woken.attempts, 0);

    let ready = encode(
        &mut store,
        &mut worker,
        &cap,
        &mut ids,
        send,
        &send_payload,
        12,
    );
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
            remote: cap.remote_i64::<()>(70),
            prefer_visible: |id, _| id,
            now_ms: 10,
        },
    )
    .unwrap();
    let send_payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let send = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &send_payload, 11))
        .unwrap();
    let mut cold = IdMap::new();
    let encoded = encode(
        &mut store,
        &mut worker,
        &cap,
        &mut cold,
        send,
        &send_payload,
        11,
    );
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
            optimistic: winner,
            remote: cap.remote_i64::<()>(5),
            prefer_visible: |id, _| id,
            now_ms: 10,
        },
    )
    .unwrap();
    let outcome = bind_and_persist(
        &mut store,
        &mut worker,
        &mut IdCtx {
            cap: &cap,
            ids: &mut ids,
        },
        BindAsk {
            kind: CHAT,
            optimistic: dropped,
            remote: cap.remote_i64::<()>(5),
            prefer_visible: |_, holder| holder,
            now_ms: 11,
        },
    )
    .unwrap();
    assert_eq!(outcome, BindOutcome::Collapsed { winner, dropped });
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
    let encoded = encode(
        &mut store,
        &mut worker,
        &cap,
        &mut cold,
        send,
        &send_payload,
        12,
    );
    assert!(matches!(encoded, EncodeLease::Ready(_)));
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
