use crate::{BindOutcome, CodecCap, EntityKind, IdMap, LocalId, RouteParamProjection};

fn keep_optimistic<T>(optimistic: LocalId<T>, _holder: LocalId<T>) -> LocalId<T> {
    optimistic
}

#[test]
fn route_round_trips_local_remote_and_scoped() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let unbound = map.mint_local::<()>(kind);
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, unbound),
        "L1"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "L1"),
        Some(unbound)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "1"),
        None
    );

    let min_local = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        min_local,
        codec.remote_i64::<()>(i64::MIN),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, min_local),
        "I-9223372036854775808"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "I-9223372036854775808"),
        Some(min_local)
    );

    let max_local = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        max_local,
        codec.remote_i64::<()>(i64::MAX),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, max_local),
        "I9223372036854775807"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "I9223372036854775807"),
        Some(max_local)
    );

    let text_local = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        text_local,
        codec.remote_text::<()>("50").unwrap(),
        keep_optimistic,
    );
    let int_local = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        int_local,
        codec.remote_i64::<()>(50),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, text_local),
        "T50"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "T50"),
        Some(text_local)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "I50"),
        Some(int_local)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "50"),
        None
    );

    let scoped = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        scoped,
        codec.remote_scoped::<()>(kind, 7, 1),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, scoped),
        "S1/7/1"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "S1/7/1"),
        Some(scoped)
    );

    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "nope"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "0"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "01"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "L0"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "L01"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "I01"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "I-0"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "I+1"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "S7/1"),
        None
    );
}

#[test]
fn local_decimal_does_not_follow_a_remote_with_the_same_digits() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let unbound = map.mint_local::<()>(kind);
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, unbound),
        "L1"
    );
    let other = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        other,
        codec.remote_i64::<()>(1),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "L1"),
        Some(unbound)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "I1"),
        Some(other)
    );
    map.bind_or_collapse(
        &codec,
        kind,
        unbound,
        codec.remote_i64::<()>(777),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "L1"),
        Some(unbound)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "I1"),
        Some(other)
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, unbound),
        "I777"
    );
    let text_local = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        text_local,
        codec.remote_text::<()>("2").unwrap(),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "L2"),
        Some(other)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "T2"),
        Some(text_local)
    );
    let tagged = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        tagged,
        codec.remote_text::<()>("I1").unwrap(),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, tagged),
        "TI1"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "TI1"),
        Some(tagged)
    );
}

#[test]
fn dropped_local_decimal_parses_to_the_winner() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let winner = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(90);
    let dropped = match map.resolve_or_mint(&codec, kind, remote.clone()) {
        BindOutcome::Minted(id) => id,
        other => panic!("expected minted, got {other:?}"),
    };
    map.bind_or_collapse(&codec, kind, winner, remote, keep_optimistic);
    let param = std::format!("L{}", dropped.raw());
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, &param),
        Some(winner)
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, dropped),
        "I90"
    );
}

#[test]
fn text_and_scoped_route_tags_do_not_collide() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let text_local = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        text_local,
        codec.remote_text::<()>("7/1").unwrap(),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, text_local),
        "T7/1"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "T7/1"),
        Some(text_local)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "S1/7/1"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "7/1"),
        None
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "S7/1"),
        None
    );
    let scoped = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        scoped,
        codec.remote_scoped::<()>(kind, 7, 1),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, scoped),
        "S1/7/1"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "S1/7/1"),
        Some(scoped)
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "T7/1"),
        Some(text_local)
    );
}
