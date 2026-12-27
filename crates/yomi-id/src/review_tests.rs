use crate::{
    BindOutcome, CodecCap, EntityKind, IdMap, LocalId, RouteParamProjection, TEXT_BYTE_CAP,
};

fn keep_optimistic<T>(optimistic: LocalId<T>, _holder: LocalId<T>) -> LocalId<T> {
    optimistic
}

fn minted<T>(outcome: BindOutcome<T>) -> LocalId<T> {
    match outcome {
        BindOutcome::Minted(id) => id,
        other => panic!("expected minted, got {other:?}"),
    }
}

fn i64_of(codec: &CodecCap, map: &IdMap, kind: EntityKind, local: LocalId<()>) -> Option<i64> {
    map.require_remote(codec, kind, local)
        .ok()
        .and_then(|remote| codec.i64(&remote))
}

#[test]
fn late_ack_of_a_dropped_alias_keeps_the_pair() {
    let codec = CodecCap::new();
    let kind = EntityKind(1);
    for prefer_holder in [false, true] {
        let mut map = IdMap::new();
        let optimistic = map.mint_local::<()>(kind);
        let remote = codec.remote_i64::<()>(100);
        let polled = minted(map.resolve_or_mint(&codec, kind, remote.clone()));
        let prefer = |optimistic: LocalId<()>, holder: LocalId<()>| {
            if prefer_holder { holder } else { optimistic }
        };
        let (winner, dropped) =
            match map.bind_or_collapse(&codec, kind, optimistic, remote.clone(), prefer) {
                BindOutcome::Collapsed { winner, dropped } => (winner, dropped),
                other => panic!("expected collapse, got {other:?}"),
            };
        assert!(winner == polled || dropped == polled);
        assert_eq!(
            map.bind_or_collapse(&codec, kind, dropped, remote.clone(), prefer),
            BindOutcome::Existing(winner)
        );
        assert_eq!(map.len(), 1);
        assert_eq!(i64_of(&codec, &map, kind, winner), Some(100));
        assert_eq!(i64_of(&codec, &map, kind, dropped), Some(100));
        assert_eq!(
            map.resolve_or_mint(&codec, kind, remote),
            BindOutcome::Existing(winner)
        );
        let _ = polled;
    }
}

#[test]
fn late_ack_on_a_chain_stays_on_the_latest_winner() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(3);
    let winner_b = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(80);
    let dropped_a = minted(map.resolve_or_mint(&codec, kind, remote.clone()));
    map.bind_or_collapse(&codec, kind, winner_b, remote.clone(), keep_optimistic);
    let winner_c = map.mint_local::<()>(kind);
    map.bind_or_collapse(&codec, kind, winner_c, remote.clone(), keep_optimistic);
    assert_eq!(
        map.bind_or_collapse(&codec, kind, dropped_a, remote.clone(), keep_optimistic),
        BindOutcome::Existing(winner_c)
    );
    for local in [dropped_a, winner_b, winner_c] {
        assert_eq!(i64_of(&codec, &map, kind, local), Some(80));
    }
    assert_eq!(
        map.resolve_or_mint(&codec, kind, remote),
        BindOutcome::Existing(winner_c)
    );
    assert_eq!(map.len(), 1);
}

#[test]
fn late_ack_of_a_dropped_id_onto_a_new_remote_rebinds_the_winner() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let optimistic = map.mint_local::<()>(kind);
    let first = codec.remote_i64::<()>(100);
    let dropped = minted(map.resolve_or_mint(&codec, kind, first.clone()));
    map.bind_or_collapse(&codec, kind, optimistic, first.clone(), keep_optimistic);
    let second = codec.remote_i64::<()>(200);
    assert_eq!(
        map.bind_or_collapse(&codec, kind, dropped, second.clone(), keep_optimistic),
        BindOutcome::Existing(optimistic)
    );
    assert_eq!(map.len(), 1);
    assert_eq!(i64_of(&codec, &map, kind, optimistic), Some(200));
    assert_eq!(i64_of(&codec, &map, kind, dropped), Some(200));
    assert_eq!(
        map.resolve_or_mint(&codec, kind, second),
        BindOutcome::Existing(optimistic)
    );
    let reminted = minted(map.resolve_or_mint(&codec, kind, first));
    assert_ne!(reminted, optimistic);
    assert_ne!(reminted, dropped);
    assert_eq!(map.len(), 2);
}

#[test]
fn never_minted_local_stays_unbound() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let bogus = LocalId::<()>::from_raw(999);
    assert_eq!(
        map.bind_or_collapse(
            &codec,
            kind,
            bogus,
            codec.remote_i64::<()>(1),
            keep_optimistic,
        ),
        BindOutcome::Existing(bogus)
    );
    assert!(map.is_empty());
    assert!(map.require_remote(&codec, kind, bogus).is_err());
    assert_eq!(map.mint_local::<()>(kind).raw(), 1);
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "L999"),
        None
    );
}

#[test]
fn cold_restore_keeps_the_local() {
    let codec = CodecCap::new();
    let mut map = IdMap::with_caps(1, 1);
    let kind = EntityKind(1);
    let first = minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(5)));
    let _second = minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(6)));
    assert!(map.evictions() >= 1);
    assert_eq!(map.len(), 1);
    assert!(map.require_remote(&codec, kind, first).is_ok());
    assert_eq!(
        map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(5)),
        BindOutcome::Existing(first)
    );
}

#[test]
fn cold_expiry_mints_a_new_local() {
    let codec = CodecCap::new();
    let mut map = IdMap::with_caps(1, 1);
    let kind = EntityKind(1);
    let first = minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(5)));
    minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(6)));
    minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(7)));
    assert!(map.require_remote(&codec, kind, first).is_err());
    let again = minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(5)));
    assert_ne!(again, first);
}

#[test]
fn text_byte_cap_discards_the_overflow() {
    let codec = CodecCap::new();
    let mut plain = IdMap::new();
    let kind = EntityKind(1);
    minted(plain.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(1)));
    assert_eq!(plain.text_bytes(), 0);

    let mut map = IdMap::new();
    let body = std::vec![b'a'; TEXT_BYTE_CAP];
    let text = core::str::from_utf8(&body).unwrap();
    let first = minted(map.resolve_or_mint(&codec, kind, codec.remote_text::<()>(text).unwrap()));
    assert_eq!(map.text_bytes(), TEXT_BYTE_CAP);
    assert_eq!(map.len(), 1);
    assert_eq!(
        codec.text(&map.require_remote(&codec, kind, first).unwrap()),
        Some(text)
    );
    let other = std::vec![b'b'; TEXT_BYTE_CAP];
    let other_text = core::str::from_utf8(&other).unwrap();
    minted(map.resolve_or_mint(&codec, kind, codec.remote_text::<()>(other_text).unwrap()));
    assert_eq!(map.len(), 1);
    assert!(map.text_bytes() <= TEXT_BYTE_CAP);
    assert!(map.require_remote(&codec, kind, first).is_err());
    let again = minted(map.resolve_or_mint(&codec, kind, codec.remote_text::<()>(text).unwrap()));
    assert_ne!(again, first);
    assert!(map.text_bytes() <= TEXT_BYTE_CAP);
    assert_eq!(map.len(), 1);
}

#[test]
fn promote_does_not_double_count_text() {
    let codec = CodecCap::new();
    let mut map = IdMap::with_caps(1, 1);
    let kind = EntityKind(1);
    let text = codec.remote_text::<()>("hello").unwrap();
    let local = minted(map.resolve_or_mint(&codec, kind, text.clone()));
    assert_eq!(map.text_bytes(), 5);
    minted(map.resolve_or_mint(&codec, kind, codec.remote_i64::<()>(1)));
    assert_eq!(map.text_bytes(), 5);
    assert_eq!(
        map.resolve_or_mint(&codec, kind, text),
        BindOutcome::Existing(local)
    );
    assert_eq!(map.text_bytes(), 5);
}

#[test]
fn scoped_parent_follows_the_winner_either_order() {
    scoped_child(true);
    scoped_child(false);
}

fn scoped_child(child_first: bool) {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let winner = map.mint_local::<()>(kind);
    let dropped = map.mint_local::<()>(kind);
    let child = if child_first {
        Some(minted(map.resolve_or_mint(
            &codec,
            kind,
            codec.remote_scoped::<()>(kind, dropped.raw(), 7),
        )))
    } else {
        None
    };
    let remote = codec.remote_i64::<()>(50);
    map.bind_or_collapse(&codec, kind, dropped, remote.clone(), keep_optimistic);
    map.bind_or_collapse(&codec, kind, winner, remote, keep_optimistic);
    assert_eq!(map.canonical(kind, dropped), winner);
    let child = child.unwrap_or_else(|| {
        minted(map.resolve_or_mint(
            &codec,
            kind,
            codec.remote_scoped::<()>(kind, dropped.raw(), 7),
        ))
    });
    assert_eq!(
        map.resolve_or_mint(
            &codec,
            kind,
            codec.remote_scoped::<()>(kind, dropped.raw(), 7)
        ),
        BindOutcome::Existing(child)
    );
    assert_eq!(
        map.resolve_or_mint(
            &codec,
            kind,
            codec.remote_scoped::<()>(kind, winner.raw(), 7)
        ),
        BindOutcome::Existing(child)
    );
    let rendered = std::format!("S{}/{}/7", kind.0, winner.raw());
    let alias = std::format!("S{}/{}/7", kind.0, dropped.raw());
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, child),
        rendered
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, &rendered),
        Some(child)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, &alias),
        Some(child)
    );
    assert_eq!(map.len(), 2);
}

#[test]
fn scoped_parent_follows_only_its_own_kind() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let parent_kind = EntityKind(1);
    let other_kind = EntityKind(2);
    let child_kind = EntityKind(3);
    let parent = map.mint_local::<()>(parent_kind);
    let child = minted(map.resolve_or_mint(
        &codec,
        child_kind,
        codec.remote_scoped::<()>(parent_kind, parent.raw(), 0),
    ));
    let other = map.mint_local::<()>(other_kind);
    let child_of_other = minted(map.resolve_or_mint(
        &codec,
        child_kind,
        codec.remote_scoped::<()>(other_kind, other.raw(), 0),
    ));
    let remote = codec.remote_i64::<()>(9);
    map.bind_or_collapse(&codec, other_kind, parent, remote.clone(), keep_optimistic);
    map.bind_or_collapse(&codec, other_kind, other, remote, keep_optimistic);
    assert_eq!(map.canonical(other_kind, parent), other);
    assert_eq!(map.canonical(parent_kind, parent), parent);
    assert_eq!(
        map.resolve_or_mint(
            &codec,
            child_kind,
            codec.remote_scoped::<()>(parent_kind, parent.raw(), 0),
        ),
        BindOutcome::Existing(child)
    );
    assert_eq!(
        map.resolve_or_mint(
            &codec,
            child_kind,
            codec.remote_scoped::<()>(other_kind, other.raw(), 0),
        ),
        BindOutcome::Existing(child_of_other)
    );
    assert_ne!(child, child_of_other);
    assert_eq!(
        codec.scoped(&map.require_remote(&codec, child_kind, child).unwrap()),
        Some((parent_kind, parent.raw(), 0))
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, child_kind, child),
        std::format!("S{}/{}/0", parent_kind.0, parent.raw())
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, child_kind, child_of_other),
        std::format!("S{}/{}/0", other_kind.0, other.raw())
    );
    let winner = map.mint_local::<()>(parent_kind);
    let parent_remote = codec.remote_i64::<()>(11);
    map.bind_or_collapse(
        &codec,
        parent_kind,
        parent,
        parent_remote.clone(),
        keep_optimistic,
    );
    map.bind_or_collapse(&codec, parent_kind, winner, parent_remote, keep_optimistic);
    assert_eq!(map.canonical(parent_kind, parent), winner);
    assert_eq!(
        map.resolve_or_mint(
            &codec,
            child_kind,
            codec.remote_scoped::<()>(parent_kind, parent.raw(), 0),
        ),
        BindOutcome::Existing(child)
    );
    assert_eq!(
        codec.scoped(&map.require_remote(&codec, child_kind, child).unwrap()),
        Some((parent_kind, winner.raw(), 0))
    );
    assert_eq!(
        map.resolve_or_mint(
            &codec,
            child_kind,
            codec.remote_scoped::<()>(other_kind, other.raw(), 0),
        ),
        BindOutcome::Existing(child_of_other)
    );
}

#[test]
fn id_map_is_sync() {
    fn assert_sync<T: Sync>() {}
    assert_sync::<IdMap>();
}

#[test]
fn cold_scoped_collision_keeps_one_remote() {
    let codec = CodecCap::new();
    let parent_kind = EntityKind(1);
    let child_kind = EntityKind(3);
    for mode in 0..4 {
        let mut map = IdMap::with_caps(1, 8);
        let dropped_parent = map.mint_local::<()>(parent_kind);
        let kept_parent = map.mint_local::<()>(parent_kind);
        let admit = |map: &mut IdMap, parent: LocalId<()>| {
            minted(map.resolve_or_mint(
                &codec,
                child_kind,
                codec.remote_scoped::<()>(parent_kind, parent.raw(), 0),
            ))
        };
        let churn = |map: &mut IdMap| {
            minted(map.resolve_or_mint(&codec, EntityKind(9), codec.remote_i64::<()>(99)));
        };
        let (moved_child, kept_child) = match mode {
            0 | 3 => {
                let moved_child = admit(&mut map, dropped_parent);
                let kept_child = admit(&mut map, kept_parent);
                if mode == 0 {
                    churn(&mut map);
                }
                (moved_child, kept_child)
            }
            1 => {
                let kept_child = admit(&mut map, kept_parent);
                let moved_child = admit(&mut map, dropped_parent);
                churn(&mut map);
                (moved_child, kept_child)
            }
            _ => {
                let kept_child = admit(&mut map, kept_parent);
                churn(&mut map);
                let moved_child = admit(&mut map, dropped_parent);
                (moved_child, kept_child)
            }
        };
        assert_eq!(map.len(), 1);
        assert_ne!(moved_child, kept_child);
        let remote = codec.remote_i64::<()>(50);
        map.bind_or_collapse(
            &codec,
            parent_kind,
            dropped_parent,
            remote.clone(),
            keep_optimistic,
        );
        map.bind_or_collapse(&codec, parent_kind, kept_parent, remote, keep_optimistic);
        assert_eq!(map.canonical(parent_kind, dropped_parent), kept_parent);
        assert_eq!(map.canonical(child_kind, moved_child), kept_child);
        assert_eq!(map.canonical(child_kind, kept_child), kept_child);
        assert_eq!(
            map.resolve_or_mint(
                &codec,
                child_kind,
                codec.remote_scoped::<()>(parent_kind, dropped_parent.raw(), 0),
            ),
            BindOutcome::Existing(kept_child)
        );
        assert_eq!(
            map.resolve_or_mint(
                &codec,
                child_kind,
                codec.remote_scoped::<()>(parent_kind, kept_parent.raw(), 0),
            ),
            BindOutcome::Existing(kept_child)
        );
        assert_eq!(
            codec.scoped(&map.require_remote(&codec, child_kind, moved_child).unwrap()),
            Some((parent_kind, kept_parent.raw(), 0))
        );
        let rendered = std::format!("S{}/{}/0", parent_kind.0, kept_parent.raw());
        let alias = std::format!("S{}/{}/0", parent_kind.0, dropped_parent.raw());
        assert_eq!(
            RouteParamProjection::to_route_param(&map, child_kind, moved_child),
            rendered
        );
        assert_eq!(
            RouteParamProjection::from_route_param::<()>(&map, child_kind, &rendered),
            Some(kept_child)
        );
        assert_eq!(
            RouteParamProjection::from_route_param::<()>(&map, child_kind, &alias),
            Some(kept_child)
        );
    }
}
