#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{
    CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKey, EntityKind, IdEdge, IdMap, LocalId,
    LocalPayload,
};
use yomi_outbox::OutboxWorker;
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

const CHAT: EntityKind = EntityKind(1);
const MSG: EntityKind = EntityKind(2);

fn key(kind: EntityKind, local: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: local,
    }
}

struct StuckCodec;

impl CodecBoundary for StuckCodec {
    type DomainPayload = LocalPayload;
    type WireBytes = Vec<u8>;

    fn encode_outbound(
        _cap: &CodecCap,
        _ids: &IdMap,
        payload: &Self::DomainPayload,
        _target: yomi_id::LocalId<()>,
    ) -> Result<Self::WireBytes, EncodeWait> {
        let (_, _, keys) = LocalPayload::decode(payload.as_bytes()).unwrap();
        Err(EncodeWait::PendingRemote(keys[0]))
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
        ack_remote(cap, ack)
    }

    fn is_create_op(_op_kind: u16) -> bool {
        false
    }
}

struct BindOnDecode;

impl CodecBoundary for BindOnDecode {
    type DomainPayload = LocalPayload;
    type WireBytes = Vec<u8>;

    fn encode_outbound(
        cap: &CodecCap,
        ids: &IdMap,
        payload: &Self::DomainPayload,
        _target: yomi_id::LocalId<()>,
    ) -> Result<Self::WireBytes, EncodeWait> {
        let (_, _, keys) = LocalPayload::decode(payload.as_bytes()).unwrap();
        for key in keys {
            ids.require_remote(cap, key.kind, LocalId::<()>::from_raw(key.local_raw))?;
        }
        Ok(payload.as_bytes().to_vec())
    }

    fn is_create_op(_op_kind: u16) -> bool {
        false
    }

    fn decode_inbound<D: yomi_id::IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        if raw.len() == 8 {
            let remote = i64::from_le_bytes(raw.try_into().unwrap());
            let _ = ids
                .resolve_or_mint(cap, CHAT, cap.remote_i64::<()>(remote))
                .map_err(|_| CodecError::Decode)?;
        } else {
            let local = LocalId::<()>::from_raw(1);
            let _ = ids
                .bind_or_collapse(cap, CHAT, local, cap.remote_i64(44), |id, _| id)
                .map_err(|_| CodecError::Decode)?;
        }
        LocalPayload::encode(1, key(CHAT, 1), &[])
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
        ack_remote(cap, ack)
    }
}

fn ack_remote<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
    if ack.len() == 8 {
        let id = i64::from_le_bytes(ack.try_into().map_err(|_| CodecError::Decode)?);
        return Ok(cap.remote_i64(id));
    }
    if ack.len() == 19 && ack[0] == 3 {
        let parent_kind = EntityKind(u16::from_le_bytes(ack[1..3].try_into().unwrap()));
        let parent_local = u64::from_le_bytes(ack[3..11].try_into().unwrap());
        let id = i64::from_le_bytes(ack[11..19].try_into().unwrap());
        return Ok(cap.remote_scoped(parent_kind, parent_local, id));
    }
    Err(CodecError::Decode)
}

fn ack_i64(id: i64) -> [u8; 8] {
    id.to_le_bytes()
}

fn ack_scoped(parent_kind: EntityKind, parent_local: u64, id: i64) -> [u8; 19] {
    let mut ack = [0u8; 19];
    ack[0] = 3;
    ack[1..3].copy_from_slice(&parent_kind.0.to_le_bytes());
    ack[3..11].copy_from_slice(&parent_local.to_le_bytes());
    ack[11..19].copy_from_slice(&id.to_le_bytes());
    ack
}

#[test]
fn hydrated_dep_that_stays_pending_is_a_constraint() {
    let path = scratch("stuck");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 10, |body| {
        body.bind_ack::<StuckCodec>(CHAT, chat, &ack_i64(7), |id, _| id)?;
        Ok(())
    })
    .unwrap();
    let payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 11))
        .unwrap();
    let err = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 11, |body| {
        let claimed = body
            .with_worker(|worker, tx| worker.claim_next(tx, 11, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        body.encode_claimed::<StuckCodec>(seq, claimed.2, &payload)?;
        Ok(())
    });
    assert_eq!(err, Err(yomi_storage::StorageError::Constraint));
}

#[test]
fn claimed_row_keeps_req_id_after_collapse_and_eviction() {
    let path = scratch("req-id");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let winner = edge.mint_local::<()>(CHAT);
    let dropped = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(1, key(CHAT, dropped.raw()), &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, dropped.raw()), 1, &payload, 10))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            worker.claim_next(tx, 10, true)?.unwrap();
            Ok(())
        })
        .unwrap();
    let before = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    let req = LocalId::<()>::from_raw(before.target_local).to_req_id();
    bind(&mut store, &mut worker, &mut edge, winner, 5, false);
    bind(&mut store, &mut worker, &mut edge, dropped, 5, true);
    store
        .write_tx(|tx| {
            let mut n = 10u64;
            while n < 1_040 {
                tx.insert_alias(3, n, n + 10_000)?;
                n += 1;
            }
            let mut spins = 0u32;
            while tx.alias_count()? > yomi_storage::ALIAS_RETENTION && spins < 2_000 {
                tx.evict_alias()?;
                spins += 1;
            }
            Ok(())
        })
        .unwrap();
    let after = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(after.target_local, dropped.raw());
    assert_eq!(LocalId::<()>::from_raw(after.target_local).to_req_id(), req);
    assert_eq!(
        store
            .read_tx(|rx| rx.alias_winner(CHAT.0, dropped.raw()))
            .unwrap(),
        Some(winner.raw())
    );
}

#[test]
fn v4_payload_key_raises_high_water() {
    let path = scratch("v4-payload-high");
    let mut store = NativeStore::open(&path, 4).unwrap();
    store.run_migrations(4, &ID_MIGRATIONS[..4]).unwrap();
    let payload = LocalPayload::encode(1, key(CHAT, 1), &[key(CHAT, 40)]).unwrap();
    store
        .write_tx(|tx| {
            tx.insert_outbox(&yomi_storage::OutboxInsert {
                target_kind: 1,
                target_local: 1,
                op_kind: 1,
                payload: payload.as_bytes(),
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
    assert!(store.read_tx(|rx| rx.id_high_water()).unwrap() >= 40);
}

#[test]
fn queued_payload_encodes_after_its_alias_is_evicted() {
    let path = scratch("alias-age");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let winner = edge.mint_local::<()>(CHAT);
    let dropped = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, winner, 5, false);
    let payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, dropped.raw())]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 11))
        .unwrap();
    bind(&mut store, &mut worker, &mut edge, dropped, 5, true);
    store
        .write_tx(|tx| {
            let mut n = 10u64;
            while n < 1_040 {
                tx.insert_alias(3, n, n + 10_000)?;
                n += 1;
            }
            let mut spins = 0u32;
            while tx.alias_count()? > yomi_storage::ALIAS_RETENTION && spins < 2_000 {
                tx.evict_alias()?;
                spins += 1;
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.alias_winner(CHAT.0, dropped.raw()))
            .unwrap(),
        None
    );
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    let (_, _, keys) = LocalPayload::decode(&row.payload).unwrap();
    assert_eq!(keys, [key(CHAT, winner.raw())]);
    let stored = LocalPayload::encode(2, key(MSG, 1), &keys).unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let encoded = yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 12, |body| {
        let claimed = body
            .with_worker(|worker, tx| worker.claim_next(tx, 12, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        body.encode_claimed::<BindOnDecode>(seq, claimed.2, &stored)
    })
    .unwrap();
    assert!(matches!(encoded, yomi_id::EncodeLease::Ready(_)));
}

#[test]
fn restart_keeps_an_unbound_local_for_ack_and_inbound_resolve() {
    let path = scratch("unbound-restart");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(1, key(CHAT, chat.raw()), &[]).unwrap();
    store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, chat.raw()), 1, &payload, 10))
        .unwrap();
    store.quiesce(1_000).unwrap();
    let mut store = migrated(&path);
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let outcome = yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 11, |body| {
        body.bind_ack::<BindOnDecode>(CHAT, chat, &ack_i64(70), |id, _| id)
    })
    .unwrap();
    assert_eq!(outcome, yomi_id::BindOutcome::Existing(chat));
    let mut inbound = yomi_outbox::open_edge(&store).unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut inbound, 12, |body| {
        body.decode::<BindOnDecode>(&ack_i64(70))?;
        Ok(())
    })
    .unwrap();
    let next = inbound.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
}

#[test]
fn decode_inbound_persists_and_wakes_in_the_same_tx() {
    let path = scratch("decode-wake");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.park_waiting_remote(tx, seq, claimed.2, key(CHAT, chat.raw()))?;
            Ok(())
        })
        .unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.decode::<BindOnDecode>(b"x")?;
        Ok(())
    })
    .unwrap();
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .read_tx(|rx| rx.outbox_state(seq))
            .unwrap()
            .unwrap()
            .status,
        0
    );
}

#[test]
fn scoped_child_parent_survives_reopen() {
    let path = scratch("scoped");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let winner = edge.mint_local::<()>(CHAT);
    let dropped = edge.mint_local::<()>(CHAT);
    let child = edge.mint_local::<()>(MSG);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, winner, 5, false);
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 11, |body| {
        body.bind_ack::<BindOnDecode>(MSG, child, &ack_scoped(CHAT, dropped.raw(), 9), |id, _| id)?;
        Ok(())
    })
    .unwrap();
    bind(&mut store, &mut worker, &mut edge, dropped, 5, true);
    store.quiesce(1_000).unwrap();
    let store = migrated(&path);
    let row = store
        .read_tx(|rx| rx.id_by_local(MSG.0, child.raw()))
        .unwrap()
        .unwrap();
    assert_eq!(row.parent_local, winner.raw());
}

fn bind(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    optimistic: LocalId<()>,
    remote: i64,
    prefer_holder: bool,
) {
    yomi_outbox::edge_commit(store, worker, edge, 12, |body| {
        if prefer_holder {
            body.bind_ack::<BindOnDecode>(CHAT, optimistic, &ack_i64(remote), |_, holder| holder)?;
        } else {
            body.bind_ack::<BindOnDecode>(CHAT, optimistic, &ack_i64(remote), |id, _| id)?;
        }
        Ok(())
    })
    .unwrap();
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
