#![cfg(not(target_arch = "wasm32"))]

use yomi_id::{
    BindOutcome, CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKind, IdDecode, LocalId,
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
        _target: yomi_id::LocalId<()>,
    ) -> Result<Self::WireBytes, EncodeWait> {
        ChatCodec::encode_outbound(cap, ids, payload, _target)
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

    fn is_create_op(_op_kind: u16) -> bool {
        false
    }
}

struct CollapseThenResolve;

impl CodecBoundary for CollapseThenResolve {
    type DomainPayload = LocalPayload;
    type WireBytes = Vec<u8>;

    fn encode_outbound(
        cap: &CodecCap,
        ids: &yomi_id::IdMap,
        payload: &Self::DomainPayload,
        _target: yomi_id::LocalId<()>,
    ) -> Result<Self::WireBytes, EncodeWait> {
        ChatCodec::encode_outbound(cap, ids, payload, _target)
    }

    fn decode_inbound<D: IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let dropped = LocalId::<()>::from_raw(u64::from_le_bytes(raw[0..8].try_into().unwrap()));
        let parent = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let child_remote = i64::from_le_bytes(raw[16..24].try_into().unwrap());
        let _ = ids
            .bind_or_collapse(cap, CHAT, dropped, cap.remote_i64(10), |_, holder| holder)
            .map_err(|_| CodecError::Decode)?;
        let local = match ids
            .resolve_or_mint(
                cap,
                MSG,
                cap.remote_scoped::<()>(CHAT, parent, child_remote),
            )
            .map_err(|_| CodecError::Decode)?
        {
            BindOutcome::Existing(local) | BindOutcome::Minted(local) => local,
            BindOutcome::Collapsed { winner, .. } => winner,
        };
        LocalPayload::encode(1, key(MSG, local.raw()), &[])
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
        ChatCodec::remote_from_ack(cap, ack)
    }

    fn is_create_op(_op_kind: u16) -> bool {
        false
    }
}

struct CollapseThenBind;

impl CodecBoundary for CollapseThenBind {
    type DomainPayload = ();
    type WireBytes = ();

    fn encode_outbound(
        _cap: &CodecCap,
        _ids: &yomi_id::IdMap,
        _payload: &Self::DomainPayload,
        _target: yomi_id::LocalId<()>,
    ) -> Result<Self::WireBytes, EncodeWait> {
        Ok(())
    }

    fn decode_inbound<D: IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let dropped = LocalId::<()>::from_raw(u64::from_le_bytes(raw.try_into().unwrap()));
        let remote = cap.remote_i64(10);
        let _ = ids
            .bind_or_collapse(cap, CHAT, dropped, remote, |_, holder| holder)
            .map_err(|_| CodecError::Decode)?;
        let again = cap.remote_i64(10);
        let _ = ids
            .bind_or_collapse(cap, CHAT, dropped, again, |_, holder| holder)
            .map_err(|_| CodecError::Decode)?;
        Ok(())
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
        ChatCodec::remote_from_ack(cap, ack)
    }

    fn is_create_op(_op_kind: u16) -> bool {
        false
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

fn decode_child_case(cold: bool) {
    let path = scratch(if cold {
        "decode-child-cold"
    } else {
        "decode-child"
    });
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
        (MSG, child, CHAT, dropped.raw(), 3),
    );
    let mut edge = if cold {
        yomi_outbox::open_edge(&store).unwrap()
    } else {
        warm
    };
    let mut raw = [0u8; 24];
    raw[0..8].copy_from_slice(&dropped.raw().to_le_bytes());
    raw[8..16].copy_from_slice(&dropped.raw().to_le_bytes());
    raw[16..24].copy_from_slice(&3i64.to_le_bytes());
    let payload = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.decode::<CollapseThenResolve>(&raw)
    })
    .expect("collapse then resolve must see the retargeted child");
    assert_eq!(payload.target().local_raw, child.raw());
    assert_eq!(
        store
            .read_tx(|rx| rx.id_by_local(MSG.0, child.raw()))
            .unwrap()
            .map(|row| row.parent_local),
        Some(winner.raw())
    );
}

fn decode_rebind_case(cold: bool) {
    let path = scratch(if cold {
        "decode-rebind-cold"
    } else {
        "decode-rebind"
    });
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let winner = warm.mint_local::<()>(CHAT);
    let dropped = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, CHAT, winner, 10, false).unwrap();
    if cold {
        store
            .write_tx(|tx| {
                tx.put_entity(
                    CHAT.0,
                    dropped.raw(),
                    b"chat",
                    yomi_storage::EntityParentWrite::Keep,
                    yomi_storage::EntityRankWrite::Keep,
                )
            })
            .unwrap();
    }
    let mut edge = if cold {
        yomi_outbox::open_edge(&store).unwrap()
    } else {
        warm
    };
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.decode::<CollapseThenBind>(&dropped.raw().to_le_bytes())?;
        Ok(())
    })
    .expect("collapse then bind of the dropped local");
    assert_eq!(
        store
            .read_tx(|rx| rx.alias_winner(CHAT.0, dropped.raw()))
            .unwrap(),
        Some(winner.raw())
    );
    assert_eq!(edge.ids().canonical(CHAT, dropped).raw(), winner.raw());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, dropped.raw()))
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, winner.raw()))
            .unwrap()
            .is_some()
    );
}

#[test]
fn decode_collapse_then_resolve_keeps_the_stored_child() {
    decode_child_case(false);
    decode_child_case(true);
}

#[test]
fn decode_collapse_then_bind_the_dropped_local() {
    decode_rebind_case(false);
    decode_rebind_case(true);
}

#[test]
fn partial_cache_child_collapse_hydrates_the_disk_holder() {
    let path = scratch("partial-child");
    let mut store = migrated(&path);
    let mut warm = yomi_outbox::open_edge(&store).unwrap();
    let parent_winner = warm.mint_local::<()>(CHAT);
    let parent_dropped = warm.mint_local::<()>(CHAT);
    let child_dropped = warm.mint_local::<()>(MSG);
    let child_winner = warm.mint_local::<()>(MSG);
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
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.decode::<ResolveCodec>(&ack_scoped(CHAT, parent_dropped.raw(), 9))?;
        Ok(())
    })
    .unwrap();
    assert!(
        edge.ids()
            .bound_remote(&CodecCap::new(), MSG, child_dropped)
            .is_some()
    );
    assert!(
        edge.ids()
            .bound_remote(&CodecCap::new(), MSG, child_winner)
            .is_none()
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
    .expect("partial-cache collapse must hydrate the disk-only holder");
    assert_eq!(
        edge.ids().canonical(MSG, child_dropped).raw(),
        child_winner.raw()
    );
    let cap = CodecCap::new();
    let remote = edge
        .ids()
        .bound_remote(&cap, MSG, child_winner)
        .expect("child_winner must be cached");
    let row = store
        .read_tx(|rx| rx.id_by_local(MSG.0, child_winner.raw()))
        .unwrap()
        .unwrap();
    assert_eq!(cap.scoped(&remote).unwrap().1, row.parent_local);
    assert_eq!(row.parent_local, parent_winner.raw());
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
