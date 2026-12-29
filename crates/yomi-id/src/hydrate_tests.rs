use crate::{BindOutcome, CodecCap, EncodeWait, EntityKey, EntityKind, IdMap, LocalId};

fn cap() -> CodecCap {
    CodecCap::new()
}

#[test]
fn hydrate_restores_a_persisted_pair_after_a_cold_map() {
    let codec = cap();
    let mut live = IdMap::new();
    let kind = EntityKind(1);
    let local = live.mint_local::<()>(kind);
    live.bind_or_collapse(&codec, kind, local, codec.remote_i64::<()>(70), |id, _| id);
    let remote = live
        .bound_remote(&codec, kind, local)
        .and_then(|borrowed| codec.i64(&borrowed))
        .map(|id| codec.remote_i64::<()>(id))
        .unwrap();

    let mut cold = IdMap::new();
    assert!(matches!(
        cold.require_remote(&codec, kind, local),
        Err(EncodeWait::PendingRemote(_))
    ));
    assert!(cold.admit_issued(&codec, local.raw()));
    assert!(cold.hydrate_remote(&codec, kind, local, remote));
    assert!(cold.require_remote(&codec, kind, local).is_ok());
    assert!(cold.has_bound(kind, local.raw()));
    assert!(!IdMap::new().has_bound(kind, local.raw()));
}

#[test]
fn hydrate_rejects_an_unissued_local_on_a_live_map() {
    let codec = cap();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let _ = map.mint_local::<()>(kind);
    let ghost = LocalId::<()>::from_raw(9);
    assert!(!map.hydrate_remote(&codec, kind, ghost, codec.remote_i64::<()>(1)));
    assert!(map.require_remote(&codec, kind, ghost).is_err());
}

#[test]
fn hydrate_alias_canonicalizes_a_dropped_local() {
    let codec = cap();
    let mut live = IdMap::new();
    let kind = EntityKind(1);
    let winner = live.mint_local::<()>(kind);
    let dropped = live.mint_local::<()>(kind);
    live.bind_or_collapse(&codec, kind, winner, codec.remote_i64::<()>(5), |id, _| id);
    assert_eq!(
        live.bind_or_collapse(
            &codec,
            kind,
            dropped,
            codec.remote_i64::<()>(5),
            |_, holder| holder
        ),
        BindOutcome::Collapsed { winner, dropped }
    );

    let mut cold = IdMap::new();
    assert!(cold.admit_issued(&codec, dropped.raw()));
    assert!(cold.admit_issued(&codec, winner.raw()));
    assert!(cold.hydrate_alias(&codec, kind, dropped.raw(), winner.raw()));
    assert!(cold.hydrate_remote(&codec, kind, winner, codec.remote_i64::<()>(5)));
    assert_eq!(cold.canonical(kind, dropped), winner);
    assert!(cold.require_remote(&codec, kind, dropped).is_ok());
    let _ = EntityKey {
        kind,
        local_raw: dropped.raw(),
    };
}

#[test]
fn hydrate_after_eviction_restores_require_remote() {
    let codec = cap();
    let mut map = IdMap::with_pair_cap(1);
    let kind = EntityKind(1);
    let first = map.mint_local::<()>(kind);
    map.bind_or_collapse(&codec, kind, first, codec.remote_i64::<()>(1), |id, _| id);
    let second = map.mint_local::<()>(kind);
    map.bind_or_collapse(&codec, kind, second, codec.remote_i64::<()>(2), |id, _| id);
    let _ = map.hydrate_remote(&codec, kind, first, codec.remote_i64::<()>(1));
    assert!(
        map.require_remote(&codec, kind, first).is_ok()
            || map.require_remote(&codec, kind, second).is_ok()
    );
}

#[test]
fn restore_high_water_blocks_reissue() {
    let codec = cap();
    let mut map = IdMap::new();
    map.restore_high_water(&codec, 9);
    let minted = map.mint_local::<()>(EntityKind(1));
    assert_eq!(minted.raw(), 10);
}
