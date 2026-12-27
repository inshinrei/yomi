use crate::{
    BindOutcome, CodecCap, EncodeWait, EntityKey, EntityKind, IdMap, LocalId, PAIR_CAP,
    RouteParamProjection,
};

fn cap() -> CodecCap {
    CodecCap::new()
}

fn keep_optimistic<T>(optimistic: LocalId<T>, _holder: LocalId<T>) -> LocalId<T> {
    optimistic
}

fn minted<T>(outcome: BindOutcome<T>) -> LocalId<T> {
    match outcome {
        BindOutcome::Minted(id) => id,
        other => panic!("expected minted, got {other:?}"),
    }
}

#[test]
fn mint_starts_at_one_and_inserts_nothing() {
    let mut map = IdMap::new();
    let first = map.mint_local::<()>(EntityKind(1));
    let second = map.mint_local::<()>(EntityKind(2));
    assert_eq!(first.raw(), 1);
    assert_eq!(second.raw(), 2);
    assert!(map.is_empty());
    assert_eq!(map.len(), 0);
}

#[test]
fn resolve_mints_each_shape_once() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let int_id = minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(9)));
    let text = codec.remote_text::<()>("sn").unwrap();
    let text_id = minted(map.resolve_or_mint(&codec, kind, text));
    let scoped_id =
        minted(map.resolve_or_mint(&codec, kind, codec.remote_scoped::<()>(kind, 4, 8)));
    assert_eq!(
        map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(9)),
        BindOutcome::Existing(int_id)
    );
    assert_eq!(
        map.resolve_or_mint(&codec, kind, codec.remote_text::<()>("sn").unwrap()),
        BindOutcome::Existing(text_id)
    );
    assert_eq!(
        map.resolve_or_mint(&codec, kind, codec.remote_scoped::<()>(kind, 4, 8)),
        BindOutcome::Existing(scoped_id)
    );
    assert_eq!(map.len(), 3);
    let other_kind = minted(map.resolve_or_mint(&codec, EntityKind(2), codec.remote_i64::<()>(9)));
    assert_ne!(other_kind, int_id);
    assert_eq!(map.len(), 4);
}

#[test]
fn unbound_local_is_pending() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let local = map.mint_local::<()>(kind);
    match map.require_remote(&codec, kind, local) {
        Err(EncodeWait::PendingRemote(key)) => {
            assert_eq!(key, EntityKey { kind, local_raw: 1 });
        }
        Ok(_) => panic!("unbound local returned a remote"),
    }
}

#[test]
fn ack_then_poll_keeps_the_optimistic_local() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let optimistic = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(40);
    assert_eq!(
        map.bind_or_collapse(&codec, kind, optimistic, remote.clone(), keep_optimistic),
        BindOutcome::Existing(optimistic)
    );
    assert_eq!(
        map.resolve_or_mint(&codec, kind, remote),
        BindOutcome::Existing(optimistic)
    );
    assert_eq!(map.len(), 1);
}

#[test]
fn poll_then_ack_collapses_onto_the_optimistic_local() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let optimistic = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(41);
    let polled = minted(map.resolve_or_mint(&codec, kind, remote.clone()));
    assert_eq!(
        map.bind_or_collapse(&codec, kind, optimistic, remote.clone(), keep_optimistic),
        BindOutcome::Collapsed {
            winner: optimistic,
            dropped: polled,
        }
    );
    assert_eq!(map.canonical(kind, polled), optimistic);
    assert_eq!(
        codec.i64(&map.require_remote(&codec, kind, polled).unwrap()),
        Some(41)
    );
    assert_eq!(
        map.resolve_or_mint(&codec, kind, remote.clone()),
        BindOutcome::Existing(optimistic)
    );
    assert_eq!(map.len(), 1);
    assert_eq!(
        map.bind_or_collapse(&codec, kind, optimistic, remote, keep_optimistic),
        BindOutcome::Existing(optimistic)
    );
    assert_eq!(map.len(), 1);
}

#[test]
fn a_third_id_keeps_the_current_holder() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let optimistic = map.mint_local::<()>(kind);
    let third = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(42);
    let holder = minted(map.resolve_or_mint(&codec, kind, remote.clone()));
    assert_eq!(
        map.bind_or_collapse(&codec, kind, optimistic, remote, |_, _| third),
        BindOutcome::Collapsed {
            winner: holder,
            dropped: optimistic,
        }
    );
}

#[test]
fn rebind_drops_the_old_remote() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let local = map.mint_local::<()>(kind);
    let first = codec.remote_i64::<()>(1);
    let second = codec.remote_i64::<()>(2);
    map.bind_or_collapse(&codec, kind, local, first.clone(), keep_optimistic);
    map.bind_or_collapse(&codec, kind, local, second, keep_optimistic);
    let minted_again = minted(map.resolve_or_mint(&codec, kind, first));
    assert_ne!(minted_again, local);
}

#[test]
fn hundred_seed_poll_and_ack_race() {
    let codec = cap();
    for seed in 0..100u64 {
        let kind = EntityKind((seed as u16) + 1);
        let remote_raw = seed as i64 + 1;
        poll_then_ack(&codec, kind, remote_raw);
        ack_then_poll(&codec, kind, remote_raw);
    }
}

fn poll_then_ack(codec: &CodecCap, kind: EntityKind, remote_raw: i64) {
    let mut map = IdMap::new();
    let optimistic = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(remote_raw);
    let polled = minted(map.resolve_or_mint(codec, kind, remote.clone()));
    assert_eq!(
        map.bind_or_collapse(codec, kind, optimistic, remote.clone(), keep_optimistic),
        BindOutcome::Collapsed {
            winner: optimistic,
            dropped: polled,
        }
    );
    assert_eq!(map.canonical(kind, polled), optimistic);
    assert_eq!(
        codec.i64(&map.require_remote(codec, kind, optimistic).unwrap()),
        Some(remote_raw)
    );
    assert_eq!(
        map.resolve_or_mint(codec, kind, remote),
        BindOutcome::Existing(optimistic)
    );
    assert_eq!(map.len(), 1);
}

fn ack_then_poll(codec: &CodecCap, kind: EntityKind, remote_raw: i64) {
    let mut map = IdMap::new();
    let optimistic = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(remote_raw);
    assert_eq!(
        map.bind_or_collapse(codec, kind, optimistic, remote.clone(), keep_optimistic),
        BindOutcome::Existing(optimistic)
    );
    assert_eq!(
        map.resolve_or_mint(codec, kind, remote),
        BindOutcome::Existing(optimistic)
    );
    assert_eq!(map.canonical(kind, optimistic), optimistic);
    assert_eq!(map.len(), 1);
}

#[test]
fn alias_ring_forgets_the_oldest_collapse() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(7);
    let winner = map.mint_local::<()>(kind);
    let mut dropped = std::vec::Vec::new();
    for offset in 0..1025i64 {
        let remote = codec.remote_i64::<()>(20_000 + offset);
        let other = minted(map.resolve_or_mint(&codec, kind, remote.clone()));
        match map.bind_or_collapse(&codec, kind, winner, remote, keep_optimistic) {
            BindOutcome::Collapsed {
                winner: got,
                dropped: lost,
            } => {
                assert_eq!(got, winner);
                assert_eq!(lost, other);
                dropped.push(lost);
            }
            other => panic!("expected collapse, got {other:?}"),
        }
    }
    assert_eq!(map.canonical(kind, dropped[0]), dropped[0]);
    assert_eq!(map.canonical(kind, *dropped.last().unwrap()), winner);
    assert_eq!(map.len(), 1);
    assert!(matches!(
        map.require_remote(&codec, kind, dropped[0]),
        Err(EncodeWait::PendingRemote(_))
    ));
    let expired = std::format!("L{}", dropped[0].raw());
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, &expired),
        Some(dropped[0])
    );
    let live = std::format!("L{}", dropped.last().unwrap().raw());
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, &live),
        Some(winner)
    );
}

#[test]
fn collapse_chain_follows_to_the_latest_winner() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(8);
    let winner_b = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(80);
    let dropped_a = minted(map.resolve_or_mint(&codec, kind, remote.clone()));
    map.bind_or_collapse(&codec, kind, winner_b, remote.clone(), keep_optimistic);
    let winner_c = map.mint_local::<()>(kind);
    map.bind_or_collapse(&codec, kind, winner_c, remote, keep_optimistic);
    assert_eq!(map.canonical(kind, dropped_a), winner_c);
    assert_eq!(map.canonical(kind, winner_b), winner_c);
}

#[test]
fn small_cap_evicts_then_mints_again() {
    let codec = cap();
    let mut map = IdMap::with_pair_cap(8);
    let kind = EntityKind(1);
    let mut ids = std::vec::Vec::new();
    for raw in 1..=8i64 {
        let id = minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(raw)));
        ids.push((raw, id));
    }
    assert_eq!(map.len(), 8);
    assert_eq!(map.evictions(), 0);
    let newest = minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(100)));
    assert_eq!(map.len(), 8);
    assert!(map.evictions() >= 1);
    assert!(map.require_remote(&codec, kind, newest).is_ok());
    for (raw, id) in &ids {
        assert_eq!(
            map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(*raw)),
            BindOutcome::Existing(*id)
        );
    }
}

#[test]
fn full_cap_evicts_one_pair() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let mut ids = std::vec::Vec::with_capacity(PAIR_CAP);
    for raw in 0..PAIR_CAP {
        let id = minted(map.resolve_or_mint(
            &codec,
            kind,
            codec.remote_i64::<()>(i64::try_from(raw).unwrap()),
        ));
        ids.push(id);
    }
    assert_eq!(map.len(), PAIR_CAP);
    assert_eq!(map.evictions(), 0);
    let newest = minted(map.resolve_or_mint(
        &codec,
        kind,
        codec.remote_i64::<()>(i64::try_from(PAIR_CAP).unwrap()),
    ));
    assert_eq!(map.len(), PAIR_CAP);
    assert!(map.evictions() >= 1);
    assert!(map.require_remote(&codec, kind, newest).is_ok());
    assert!(
        ids.iter()
            .all(|id| map.require_remote(&codec, kind, *id).is_ok())
    );
    assert_eq!(
        map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(0)),
        BindOutcome::Existing(ids[0])
    );
}
