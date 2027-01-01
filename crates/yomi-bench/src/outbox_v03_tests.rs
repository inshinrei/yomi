#![cfg(not(target_arch = "wasm32"))]

use yomi_id::{EncodeLease, EntityKind, LocalPayload};
use yomi_outbox::OutboxWorker;
use yomi_storage::StoragePort;

use super::outbox_v03_support::{
    CHAT, ChatCodec, MSG, ack_i64, bind, bind_scoped, key, migrated, scratch,
};

#[test]
fn failed_row_does_not_block_alias_eviction() {
    let path = scratch("failed-evict");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let dropped = edge.mint_local::<()>(CHAT);
    let winner = edge.mint_local::<()>(CHAT);
    let payload = LocalPayload::encode(1, key(CHAT, dropped.raw()), &[]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, dropped.raw()), 1, &payload, 10))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 10, true)?.unwrap();
            worker.record_failure(tx, seq, claimed.2, false, true, None, 10, 0)?;
            Ok(())
        })
        .unwrap();
    bind(&mut store, &mut worker, &mut edge, CHAT, winner, 5, false).unwrap();
    bind(&mut store, &mut worker, &mut edge, CHAT, dropped, 5, true).unwrap();
    for round in 0..3 {
        store
            .write_tx(|tx| {
                let mut n = 0u64;
                while n < 1_100 {
                    let dropped = 10_000 + round * 2_000 + n;
                    tx.insert_alias(3, dropped, dropped + 50_000)?;
                    tx.evict_alias()?;
                    n += 1;
                }
                Ok(())
            })
            .unwrap();
        let count = store.write_tx(|tx| tx.alias_count()).unwrap();
        assert!(
            count <= yomi_storage::ALIAS_RETENTION,
            "round {round} left {count} aliases"
        );
    }
}

#[test]
fn collapse_keeps_payload_that_would_exceed_the_cap() {
    let path = scratch("payload-cap");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let dropped = edge.mint_local::<()>(CHAT);
    while edge.next_local() < 300 {
        let _ = edge.mint_local::<()>(CHAT);
    }
    let winner = edge.mint_local::<()>(CHAT);
    assert_eq!(dropped.raw(), 1);
    assert_eq!(winner.raw(), 300);
    let keys = [key(CHAT, dropped.raw()); 509];
    let payload = LocalPayload::encode(2, key(MSG, 1), &keys).unwrap();
    assert_eq!(payload.as_bytes().len(), 1_023);
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, CHAT, winner, 9, false).unwrap();
    bind(&mut store, &mut worker, &mut edge, CHAT, dropped, 9, true)
        .expect("collapse must keep the original payload");
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(row.payload, payload.as_bytes());
    let (op, target, keys) = LocalPayload::decode(&row.payload).unwrap();
    let stored = LocalPayload::encode(op, target, &keys).unwrap();
    OutboxWorker::check_enqueue(
        key(EntityKind(row.target_kind), row.target_local),
        row.op_kind,
        &stored,
    )
    .expect("pinned collapse row must stay enqueue-valid");
    assert_eq!(
        store
            .read_tx(|rx| rx.alias_winner(CHAT.0, dropped.raw()))
            .unwrap(),
        Some(winner.raw())
    );
}

#[test]
fn enqueue_keeps_payload_that_would_exceed_the_cap() {
    let path = scratch("enqueue-cap");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let dropped = edge.mint_local::<()>(CHAT);
    while edge.next_local() < 300 {
        let _ = edge.mint_local::<()>(CHAT);
    }
    let winner = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, CHAT, winner, 9, false).unwrap();
    bind(&mut store, &mut worker, &mut edge, CHAT, dropped, 9, true).unwrap();
    let keys = [key(CHAT, dropped.raw()); 509];
    let payload = LocalPayload::encode(2, key(MSG, 1), &keys).unwrap();
    assert_eq!(payload.as_bytes().len(), 1_023);
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 12))
        .expect("enqueue must keep bytes that would exceed the cap");
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(row.payload, payload.as_bytes());
    assert_eq!(row.target_local, 1);
    let (op, target, keys) = LocalPayload::decode(&row.payload).unwrap();
    let stored = LocalPayload::encode(op, target, &keys).unwrap();
    OutboxWorker::check_enqueue(
        key(EntityKind(row.target_kind), row.target_local),
        row.op_kind,
        &stored,
    )
    .expect("pinned enqueue row must stay enqueue-valid");
    assert_eq!(
        store
            .read_tx(|rx| rx.alias_winner(CHAT.0, dropped.raw()))
            .unwrap(),
        Some(winner.raw())
    );
}

#[test]
fn leased_claim_bytes_still_resolve_after_collapse_and_evict() {
    let path = scratch("lease-pin");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let winner = edge.mint_local::<()>(CHAT);
    let dropped = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, CHAT, winner, 5, false).unwrap();
    let payload = LocalPayload::encode(2, key(MSG, 1), &[key(CHAT, dropped.raw())]).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(MSG, 1), 2, &payload, 11))
        .unwrap();
    let held = store
        .write_tx(|tx| {
            let claimed = worker.claim_next(tx, 11, true)?.unwrap();
            assert_eq!(claimed.0.seq_id(), seq);
            Ok(claimed.1)
        })
        .unwrap();
    bind(&mut store, &mut worker, &mut edge, CHAT, dropped, 5, true).unwrap();
    store
        .write_tx(|tx| {
            let mut n = 10u64;
            while n < 1_040 {
                tx.insert_alias(3, n, n + 10_000)?;
                tx.evict_alias()?;
                n += 1;
            }
            Ok(())
        })
        .unwrap();
    let stored = LocalPayload::decode(&held).unwrap();
    let held_payload = LocalPayload::encode(stored.0, stored.1, &stored.2).unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let encoded = yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 12, |body| {
        let state = body
            .tx()
            .outbox_state(seq)
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        body.encode_claimed::<ChatCodec>(seq, state.lease_gen, &held_payload)
    })
    .unwrap();
    assert!(
        matches!(encoded, EncodeLease::Ready(_)),
        "held claim bytes parked or failed: {encoded:?}"
    );
}

#[test]
fn mint_after_stored_mark_does_not_reissue() {
    let path = scratch("mint-mark");
    let mut store = migrated(&path);
    let payload = LocalPayload::encode(1, key(CHAT, 5), &[]).unwrap();
    store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, 5), 1, &payload, 10))
        .unwrap();
    assert_eq!(store.read_tx(|rx| rx.id_high_water()).unwrap(), 5);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let minted = edge.mint_local::<()>(CHAT);
    assert!(
        minted.raw() > 5,
        "fresh edge minted {} with stored mark 5",
        minted.raw()
    );
}

#[test]
fn cold_decode_reuses_a_remote_already_on_disk() {
    let path = scratch("cold-decode");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let holder = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, CHAT, holder, 70, false).unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let raw = 70i64.to_le_bytes();
    let payload = yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 12, |body| {
        body.decode::<ChatCodec>(&raw)
    })
    .expect("cold decode of a persisted remote");
    assert_eq!(payload.target().local_raw, holder.raw());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, holder.raw()))
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, holder.raw() + 1))
            .unwrap()
            .is_none()
    );
}

#[test]
fn bind_commits_with_a_domain_write() {
    let path = scratch("bind-domain");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let chat = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.bind_ack::<ChatCodec>(CHAT, chat, &ack_i64(70), |id, _| id)?;
        body.tx()
            .put_entity(
                CHAT.0,
                chat.raw(),
                b"chat",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Keep,
            )
            .map_err(yomi_storage::map_err)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.entity_bytes(CHAT.0, chat.raw()))
            .unwrap()
            .as_deref(),
        Some(&b"chat"[..])
    );
}

#[test]
fn driver_restores_the_mark_before_the_first_mint() {
    let path = scratch("mint-restore");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let payload = LocalPayload::encode(1, key(CHAT, 5), &[]).unwrap();
    store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, 5), 1, &payload, 10))
        .unwrap();
    assert_eq!(store.read_tx(|rx| rx.id_high_water()).unwrap(), 5);
    let mut worker = OutboxWorker::with_defaults();
    let minted = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 11, |body| {
        Ok(body.mint_local::<()>(CHAT))
    })
    .unwrap();
    assert!(
        minted.raw() > 5,
        "driver minted {} before restoring stored mark 5",
        minted.raw()
    );
}

#[test]
fn scoped_grandchild_parent_follows_a_collapsed_child() {
    let path = scratch("grandchild");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let parent_winner = edge.mint_local::<()>(CHAT);
    let parent_dropped = edge.mint_local::<()>(CHAT);
    let child_dropped = edge.mint_local::<()>(MSG);
    let child_winner = edge.mint_local::<()>(MSG);
    let grandchild = edge.mint_local::<()>(EntityKind(3));
    let mut worker = OutboxWorker::with_defaults();
    bind(
        &mut store,
        &mut worker,
        &mut edge,
        CHAT,
        parent_winner,
        5,
        false,
    )
    .unwrap();
    bind_scoped(
        &mut store,
        &mut worker,
        &mut edge,
        (MSG, child_dropped, CHAT, parent_dropped.raw(), 9),
    );
    bind_scoped(
        &mut store,
        &mut worker,
        &mut edge,
        (MSG, child_winner, CHAT, parent_winner.raw(), 9),
    );
    bind_scoped(
        &mut store,
        &mut worker,
        &mut edge,
        (EntityKind(3), grandchild, MSG, child_dropped.raw(), 3),
    );
    bind(
        &mut store,
        &mut worker,
        &mut edge,
        CHAT,
        parent_dropped,
        5,
        true,
    )
    .unwrap();
    let row = store
        .read_tx(|rx| rx.id_by_local(EntityKind(3).0, grandchild.raw()))
        .unwrap()
        .unwrap();
    assert_eq!(
        row.parent_local,
        child_winner.raw(),
        "grandchild parent stayed on dropped child {}",
        row.parent_local
    );
}

#[test]
fn cold_scoped_grandchild_parent_follows_a_collapsed_child() {
    let path = scratch("cold-grandchild");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let parent_winner = warm.mint_local::<()>(CHAT);
    let parent_dropped = warm.mint_local::<()>(CHAT);
    let child_dropped = warm.mint_local::<()>(MSG);
    let child_winner = warm.mint_local::<()>(MSG);
    let grandchild = warm.mint_local::<()>(EntityKind(3));
    let mut worker = OutboxWorker::with_defaults();
    bind(
        &mut store,
        &mut worker,
        &mut warm,
        CHAT,
        parent_winner,
        5,
        false,
    )
    .unwrap();
    bind_scoped(
        &mut store,
        &mut worker,
        &mut warm,
        (MSG, child_dropped, CHAT, parent_dropped.raw(), 9),
    );
    bind_scoped(
        &mut store,
        &mut worker,
        &mut warm,
        (MSG, child_winner, CHAT, parent_winner.raw(), 9),
    );
    bind_scoped(
        &mut store,
        &mut worker,
        &mut warm,
        (EntityKind(3), grandchild, MSG, child_dropped.raw(), 3),
    );
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    bind(
        &mut store,
        &mut worker,
        &mut cold,
        CHAT,
        parent_dropped,
        5,
        true,
    )
    .expect("cold collapse must retarget a disk-only child holder");
    let row = store
        .read_tx(|rx| rx.id_by_local(EntityKind(3).0, grandchild.raw()))
        .unwrap()
        .unwrap();
    assert_eq!(row.parent_local, child_winner.raw());
    assert_eq!(
        cold.ids().canonical(MSG, child_dropped).raw(),
        child_winner.raw()
    );
    let cap = yomi_id::CodecCap::new();
    let remote = cold
        .ids()
        .bound_remote(&cap, MSG, child_winner)
        .expect("child_winner must be cached after collapse");
    let child = store
        .read_tx(|rx| rx.id_by_local(MSG.0, child_winner.raw()))
        .unwrap()
        .unwrap();
    assert_eq!(child.parent_local, parent_winner.raw());
    assert_eq!(cap.scoped(&remote).unwrap().1, child.parent_local);
    let resolved = yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 13, |body| {
        body.decode::<ChatCodec>(&super::outbox_v03_support::ack_scoped(
            MSG,
            child_dropped.raw(),
            3,
        ))
    })
    .expect("grandchild resolve must follow the collapsed child");
    assert_eq!(resolved.target().local_raw, grandchild.raw());
    assert_eq!(row.parent_local, child_winner.raw());
}

#[test]
fn cold_scoped_bind_persists_the_canonical_parent() {
    let path = scratch("canon-parent");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let parent_winner = edge.mint_local::<()>(CHAT);
    let parent_dropped = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(
        &mut store,
        &mut worker,
        &mut edge,
        CHAT,
        parent_winner,
        5,
        false,
    )
    .unwrap();
    bind(
        &mut store,
        &mut worker,
        &mut edge,
        CHAT,
        parent_dropped,
        5,
        true,
    )
    .unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let child = cold.mint_local::<()>(MSG);
    bind_scoped(
        &mut store,
        &mut worker,
        &mut cold,
        (MSG, child, CHAT, parent_dropped.raw(), 9),
    );
    let row = store
        .read_tx(|rx| rx.id_by_local(MSG.0, child.raw()))
        .unwrap()
        .unwrap();
    assert_eq!(row.parent_local, parent_winner.raw());
}
