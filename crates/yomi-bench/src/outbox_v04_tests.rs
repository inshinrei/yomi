#![cfg(not(target_arch = "wasm32"))]

use yomi_id::{
    BindOutcome, CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKind, IdDecode,
    LocalPayload,
};
use yomi_outbox::OutboxWorker;
use yomi_storage::StoragePort;

use super::outbox_v03_support::{
    CHAT, ChatCodec, MSG, ack_i64, ack_scoped, bind, bind_scoped, key, migrated, scratch,
};

struct ResolveCodec;

impl CodecBoundary for ResolveCodec {
    type DomainPayload = LocalPayload;
    type WireBytes = Vec<u8>;

    fn encode_outbound(
        cap: &CodecCap,
        ids: &yomi_id::IdMap,
        payload: &Self::DomainPayload,
    ) -> Result<Self::WireBytes, EncodeWait> {
        ChatCodec::encode_outbound(cap, ids, payload)
    }

    fn decode_inbound<D: IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let (kind, remote) = if raw.len() == 8 {
            (
                CHAT,
                cap.remote_i64::<()>(i64::from_le_bytes(raw.try_into().unwrap())),
            )
        } else {
            let parent_kind = EntityKind(u16::from_le_bytes(raw[1..3].try_into().unwrap()));
            let parent_local = u64::from_le_bytes(raw[3..11].try_into().unwrap());
            let id = i64::from_le_bytes(raw[11..19].try_into().unwrap());
            (MSG, cap.remote_scoped(parent_kind, parent_local, id))
        };
        let local = match ids
            .resolve_or_mint(cap, kind, remote)
            .map_err(|_| CodecError::Decode)?
        {
            BindOutcome::Existing(local) | BindOutcome::Minted(local) => local,
            BindOutcome::Collapsed { winner, .. } => winner,
        };
        LocalPayload::encode(1, key(kind, local.raw()), &[])
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
        ChatCodec::remote_from_ack(cap, ack)
    }
}

fn assert_enqueue_valid(row: &yomi_storage::OutboxRow) {
    let (op, target, keys) = LocalPayload::decode(&row.payload).unwrap();
    let payload = LocalPayload::encode(op, target, &keys).unwrap();
    OutboxWorker::check_enqueue(
        key(EntityKind(row.target_kind), row.target_local),
        row.op_kind,
        &payload,
    )
    .expect("stored row must stay enqueue-valid");
}

#[test]
fn cold_decode_returns_the_stored_integer_local() {
    let path = scratch("cold-int");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let holder = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, CHAT, holder, 70, false).unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let payload = yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 12, |body| {
        body.decode::<ResolveCodec>(&ack_i64(70))
    })
    .unwrap();
    assert_eq!(payload.target().local_raw, holder.raw());
}

#[test]
fn cold_decode_returns_the_stored_scoped_local() {
    let path = scratch("cold-scoped");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let parent = warm.mint_local::<()>(CHAT);
    let child = warm.mint_local::<()>(MSG);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, CHAT, parent, 10, false).unwrap();
    bind_scoped(
        &mut store,
        &mut worker,
        &mut warm,
        (MSG, child, CHAT, parent.raw(), 3),
    );
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let payload = yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 12, |body| {
        body.decode::<ResolveCodec>(&ack_scoped(CHAT, parent.raw(), 3))
    })
    .unwrap();
    assert_eq!(payload.target().local_raw, child.raw());
}

#[test]
fn cold_decode_follows_a_collapsed_scoped_parent() {
    let path = scratch("cold-parent");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let winner = warm.mint_local::<()>(CHAT);
    let dropped = warm.mint_local::<()>(CHAT);
    let child = warm.mint_local::<()>(MSG);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, CHAT, winner, 10, false).unwrap();
    bind_scoped(
        &mut store,
        &mut worker,
        &mut warm,
        (MSG, child, CHAT, winner.raw(), 3),
    );
    bind(&mut store, &mut worker, &mut warm, CHAT, dropped, 10, true).unwrap();
    let mut cold = yomi_outbox::open_edge(&store).unwrap();
    let payload = yomi_outbox::edge_commit(&mut store, &mut worker, &mut cold, 12, |body| {
        body.decode::<ResolveCodec>(&ack_scoped(CHAT, dropped.raw(), 3))
    })
    .expect("scoped decode must follow the collapsed parent");
    assert_eq!(payload.target().local_raw, child.raw());
}

#[test]
fn unrelated_decode_does_not_repersist_an_evicted_alias() {
    let path = scratch("alias-gone");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let winner = edge.mint_local::<()>(CHAT);
    let dropped = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, CHAT, winner, 5, false).unwrap();
    bind(&mut store, &mut worker, &mut edge, CHAT, dropped, 5, true).unwrap();
    store
        .write_tx(|tx| {
            for n in 0..1_100u64 {
                tx.insert_alias(9, 10_000 + n, 20_000 + n)?;
                tx.evict_alias()?;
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
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 13, |body| {
        body.decode::<ResolveCodec>(&ack_i64(99))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.alias_winner(CHAT.0, dropped.raw()))
            .unwrap(),
        None
    );
}

#[test]
fn enqueue_fallback_keeps_the_original_target() {
    let path = scratch("enqueue-target");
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
    let payload = LocalPayload::encode(2, key(CHAT, dropped.raw()), &keys).unwrap();
    assert_eq!(payload.as_bytes().len(), 1_023);
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, dropped.raw()), 2, &payload, 12))
        .unwrap();
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(row.target_local, dropped.raw());
    assert_eq!(row.payload, payload.as_bytes());
    assert_enqueue_valid(&row);
}

#[test]
fn collapse_fallback_keeps_the_original_target() {
    let path = scratch("collapse-target");
    let mut store = migrated(&path);
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let dropped = edge.mint_local::<()>(CHAT);
    while edge.next_local() < 300 {
        let _ = edge.mint_local::<()>(CHAT);
    }
    let winner = edge.mint_local::<()>(CHAT);
    let keys = [key(CHAT, dropped.raw()); 509];
    let payload = LocalPayload::encode(2, key(CHAT, dropped.raw()), &keys).unwrap();
    let seq = store
        .write_tx(|tx| OutboxWorker::enqueue_in_tx(tx, key(CHAT, dropped.raw()), 2, &payload, 11))
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut edge, CHAT, winner, 9, false).unwrap();
    bind(&mut store, &mut worker, &mut edge, CHAT, dropped, 9, true).unwrap();
    let row = store.read_tx(|rx| rx.outbox_row(seq)).unwrap().unwrap();
    assert_eq!(row.target_local, dropped.raw());
    assert_eq!(row.payload, payload.as_bytes());
    assert_enqueue_valid(&row);
}
