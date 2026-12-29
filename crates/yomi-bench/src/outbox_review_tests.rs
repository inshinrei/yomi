#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{
    BindAsk, CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKey, EntityKind, IdEdge, IdMap,
    LocalId, LocalPayload,
};
use yomi_outbox::{OutboxWaits, OutboxWorker};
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
    ) -> Result<Self::WireBytes, EncodeWait> {
        let (_, _, keys) = LocalPayload::decode(payload.as_bytes()).unwrap();
        Err(EncodeWait::PendingRemote(keys[0]))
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

struct BindOnDecode;

impl CodecBoundary for BindOnDecode {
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
        cap: &CodecCap,
        ids: &mut IdMap,
        _raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let local = LocalId::<()>::from_raw(1);
        let _ = ids.bind_or_collapse(cap, CHAT, local, cap.remote_i64(44), |id, _| id);
        LocalPayload::encode(1, key(CHAT, 1), &[])
    }
}

#[test]
fn hydrated_dep_that_stays_pending_is_a_constraint() {
    let path = scratch("stuck");
    let mut store = migrated(&path);
    let mut edge = IdEdge::new();
    let chat = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    let remote = edge.remote_i64::<()>(7);
    store
        .write_tx(|tx| {
            let mut waits = OutboxWaits::new(&mut worker, tx, 10);
            edge.bind_in_tx(
                &mut waits,
                BindAsk {
                    kind: CHAT,
                    optimistic: chat,
                    remote,
                    prefer_visible: |id, _| id,
                },
            )
            .map_err(yomi_storage::persist_err)?;
            Ok(())
        })
        .unwrap();
    let payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 11))
        .unwrap();
    let err = store.write_tx(|tx| {
        let claimed = worker.claim_next(tx, 11, true)?.unwrap();
        let mut waits = OutboxWaits::new(&mut worker, tx, 11);
        edge.encode_claimed::<StuckCodec>(&mut waits, seq, claimed.2, &payload)
            .map_err(yomi_storage::persist_err)?;
        Ok(())
    });
    assert_eq!(err, Err(yomi_storage::StorageError::Constraint));
}

#[test]
fn claimed_row_keeps_req_id_after_collapse_and_eviction() {
    let path = scratch("req-id");
    let mut store = migrated(&path);
    let mut edge = IdEdge::new();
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
    let mut edge = IdEdge::new();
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
    let mut cold = IdEdge::new();
    let encoded = store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 12, true)?.unwrap();
            let mut waits = OutboxWaits::new(&mut worker, tx, 12);
            cold.encode_claimed::<BindOnDecode>(&mut waits, seq, claimed.2, &stored)
                .map_err(yomi_storage::persist_err)
        })
        .unwrap();
    assert!(matches!(encoded, yomi_id::EncodeLease::Ready(_)));
}

#[test]
fn restart_keeps_an_unbound_local_for_ack_and_inbound_resolve() {
    let path = scratch("unbound-restart");
    let mut store = migrated(&path);
    let mut edge = IdEdge::new();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(1, key(CHAT, chat.raw()), &[]).unwrap();
    store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, chat.raw()), 1, &payload, 10))
        .unwrap();
    store.quiesce(1_000).unwrap();
    let mut store = migrated(&path);
    let mut cold = IdEdge::new();
    let mut worker = OutboxWorker::with_defaults();
    let remote = cold.remote_i64::<()>(70);
    store
        .write_tx(|tx| {
            let mut waits = OutboxWaits::new(&mut worker, tx, 11);
            cold.restore(&mut waits)
                .map_err(yomi_storage::persist_err)?;
            let outcome = cold
                .bind_in_tx(
                    &mut waits,
                    BindAsk {
                        kind: CHAT,
                        optimistic: chat,
                        remote,
                        prefer_visible: |id, _| id,
                    },
                )
                .map_err(yomi_storage::persist_err)?;
            assert_eq!(outcome, yomi_id::BindOutcome::Existing(chat));
            Ok(())
        })
        .unwrap();
    let mut inbound = IdEdge::new();
    let remote = inbound.remote_i64::<()>(70);
    let outcome = store
        .write_tx(|tx| {
            let mut waits = OutboxWaits::new(&mut worker, tx, 12);
            inbound
                .resolve_in_tx(&mut waits, CHAT, remote)
                .map_err(yomi_storage::persist_err)
        })
        .unwrap();
    assert_eq!(outcome, yomi_id::BindOutcome::Existing(chat));
    let next = inbound.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
}

#[test]
fn decode_inbound_persists_and_wakes_in_the_same_tx() {
    let path = scratch("decode-wake");
    let mut store = migrated(&path);
    let mut edge = IdEdge::new();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, chat.raw())]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            worker.park_waiting_remote(tx, seq, claimed.2, key(CHAT, chat.raw()), 11)?;
            Ok(())
        })
        .unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |edge, tx| {
        edge.decode_in_tx::<BindOnDecode>(tx, b"x")?;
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
    let mut edge = IdEdge::new();
    let winner = edge.mint_local::<()>(CHAT);
    let dropped = edge.mint_local::<()>(CHAT);
    let child = edge.mint_local::<()>(MSG);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, winner, 5, false);
    let child_remote = edge.remote_scoped::<()>(CHAT, dropped.raw(), 9);
    store
        .write_tx(|tx| {
            let mut waits = OutboxWaits::new(&mut worker, tx, 11);
            edge.restore(&mut waits)
                .map_err(yomi_storage::persist_err)?;
            edge.bind_in_tx(
                &mut waits,
                BindAsk {
                    kind: MSG,
                    optimistic: child,
                    remote: child_remote,
                    prefer_visible: |id, _| id,
                },
            )
            .map_err(yomi_storage::persist_err)?;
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
    let remote = edge.remote_i64(remote);
    store
        .write_tx(|tx| {
            let mut waits = OutboxWaits::new(worker, tx, 12);
            edge.bind_in_tx(
                &mut waits,
                BindAsk {
                    kind: CHAT,
                    optimistic,
                    remote,
                    prefer_visible: if prefer_holder {
                        |_, holder| holder
                    } else {
                        |id, _| id
                    },
                },
            )
            .map_err(yomi_storage::persist_err)?;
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
