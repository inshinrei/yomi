#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{
    BindOutcome, CodecBoundary, CodecCap, CodecError, EncodeLease, EncodeWait, EntityKey,
    EntityKind, IdEdge, IdMap, LocalId, LocalPayload,
};
use yomi_outbox::OutboxWorker;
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
        let req = LocalId::<()>::from_raw(payload.target().local_raw).to_req_id();
        let mut wire = req.as_bytes().to_vec();
        wire.extend_from_slice(payload.as_bytes());
        Ok(wire)
    }

    fn decode_inbound<D: yomi_id::IdDecode>(
        _cap: &CodecCap,
        _ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let (op, target, keys) = LocalPayload::decode(raw)?;
        LocalPayload::encode(op, target, &keys)
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
        if ack.len() == 8 {
            let id = i64::from_le_bytes(ack.try_into().unwrap());
            return Ok(cap.remote_i64(id));
        }
        let parent_kind = yomi_id::EntityKind(u16::from_le_bytes(ack[1..3].try_into().unwrap()));
        let parent_local = u64::from_le_bytes(ack[3..11].try_into().unwrap());
        let id = i64::from_le_bytes(ack[11..19].try_into().unwrap());
        Ok(cap.remote_scoped(parent_kind, parent_local, id))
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
    edge: &mut IdEdge,
    seq: u64,
    payload: &LocalPayload,
    now_ms: u64,
) -> EncodeLease<Vec<u8>> {
    yomi_outbox::edge_commit(store, worker, edge, now_ms, |body| {
        let claimed = body
            .with_worker(|worker, tx| worker.claim_next(tx, now_ms, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        if claimed.0.seq_id() != seq {
            return Err(yomi_id::PersistError::Constraint);
        }
        body.encode_claimed::<ChatCodec>(seq, claimed.2, payload)
    })
    .unwrap()
}

fn bind(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    optimistic: LocalId<()>,
    remote: i64,
    prefer_holder: bool,
) -> BindOutcome<()> {
    yomi_outbox::edge_commit(&mut *store, worker, edge, 12, |body| {
        if prefer_holder {
            body.bind_ack::<ChatCodec>(CHAT, optimistic, &remote.to_le_bytes(), |_, holder| holder)
        } else {
            body.bind_ack::<ChatCodec>(CHAT, optimistic, &remote.to_le_bytes(), |id, _| id)
        }
    })
    .unwrap()
}

#[test]
fn create_chat_then_message_encodes_through_codec_and_idmap() {
    let path = scratch("codec-accept");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let message = edge.mint_local::<()>(MSG);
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
    let parked = encode(&mut store, &mut worker, &mut edge, send, &send_payload, 11);
    assert_eq!(parked, EncodeLease::Parked);
    let state = store.read_tx(|rx| rx.outbox_state(send)).unwrap().unwrap();
    assert_eq!(state.status, 2);
    assert_eq!(state.attempts, 0);
    assert_eq!(state.waiting_local, Some(chat.raw()));

    bind(&mut store, &mut worker, &mut edge, chat, 70, false);
    let woken = store.read_tx(|rx| rx.outbox_state(send)).unwrap().unwrap();
    assert_eq!(woken.status, 0);
    assert!(woken.claimable);
    assert_eq!(woken.attempts, 0);

    let ready = encode(&mut store, &mut worker, &mut edge, send, &send_payload, 12);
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
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, chat, 70, false);
    let send_payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let send = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &send_payload, 11))
        .unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let encoded = encode(&mut store, &mut worker, &mut cold, send, &send_payload, 11);
    assert!(matches!(encoded, EncodeLease::Ready(_)));
}

#[test]
fn collapse_alias_survives_reopen() {
    let path = scratch("codec-alias");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let winner = edge.mint_local::<()>(CHAT);
    let dropped = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, winner, 5, false);
    let outcome = bind(&mut store, &mut worker, &mut edge, dropped, 5, true);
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
    let row = store.read_tx(|rx| rx.outbox_row(send)).unwrap().unwrap();
    let (_, _, keys) = LocalPayload::decode(&row.payload).unwrap();
    assert_eq!(keys, [key(CHAT, winner.raw())]);
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let stored = LocalPayload::encode(2, key(MSG, 1), &keys).unwrap();
    let encoded = encode(&mut store, &mut worker, &mut cold, send, &stored, 12);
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
