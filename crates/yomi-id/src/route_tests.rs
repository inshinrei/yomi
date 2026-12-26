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
        "1"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "1"),
        Some(unbound)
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
        "-9223372036854775808"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "-9223372036854775808"),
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
        "9223372036854775807"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "9223372036854775807"),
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
        RouteParamProjection::from_route_param::<()>(&map, kind, "50"),
        Some(text_local)
    );

    let scoped = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        scoped,
        codec.remote_scoped::<()>(7, 1),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::to_route_param(&map, kind, scoped),
        "7/1"
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "7/1"),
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
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(
            &map,
            kind,
            &std::format!("{}", dropped.raw()),
        ),
        Some(winner)
    );
}

#[test]
fn text_that_looks_scoped_wins_until_the_scoped_key_is_bound() {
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
        RouteParamProjection::from_route_param::<()>(&map, kind, "7/1"),
        Some(text_local)
    );
    let scoped = map.mint_local::<()>(kind);
    map.bind_or_collapse(
        &codec,
        kind,
        scoped,
        codec.remote_scoped::<()>(7, 1),
        keep_optimistic,
    );
    assert_eq!(
        RouteParamProjection::from_route_param::<()>(&map, kind, "7/1"),
        Some(scoped)
    );
}
