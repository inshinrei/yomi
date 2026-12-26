use crate::{BindOutcome, CodecCap, EntityKind, IdMap, LocalId, RemoteId};

pub fn out_of_order_poll_ack_holds() -> bool {
    let codec = CodecCap::new();
    let mut state = 0xA11A_5EEDu64;
    for seed in 0..100u64 {
        let mut map = IdMap::new();
        let kind = EntityKind((seed as u16) % 40 + 1);
        for entity in 0..4u64 {
            state = state
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(seed)
                .wrapping_add(entity);
            let remote_raw = (seed * 13 + entity + 1) as i64;
            let optimistic = map.mint_local::<()>(kind);
            let remote = codec.remote_i64::<()>(remote_raw);
            let poll_first = state & 1 == 0;
            let prefer_holder = state & 2 == 2;
            if !one_entity(
                &mut map,
                &codec,
                kind,
                optimistic,
                remote,
                poll_first,
                prefer_holder,
            ) {
                return false;
            }
        }
        if map.len() != 4 {
            return false;
        }
    }
    chain_late_ack()
}

fn one_entity(
    map: &mut IdMap,
    codec: &CodecCap,
    kind: EntityKind,
    optimistic: LocalId<()>,
    remote: RemoteId<()>,
    poll_first: bool,
    prefer_holder: bool,
) -> bool {
    let Some(remote_raw) = codec.i64(&remote) else {
        return false;
    };
    let prefer = |optimistic: LocalId<()>, holder: LocalId<()>| {
        if prefer_holder { holder } else { optimistic }
    };
    let winner = if poll_first {
        let polled = match map.resolve_or_mint(codec, kind, remote.clone()) {
            BindOutcome::Minted(id) => id,
            _ => return false,
        };
        let (winner, dropped) =
            match map.bind_or_collapse(codec, kind, optimistic, remote.clone(), prefer) {
                BindOutcome::Collapsed { winner, dropped } => (winner, dropped),
                _ => return false,
            };
        let expect = if prefer_holder { polled } else { optimistic };
        let other = if prefer_holder { optimistic } else { polled };
        if winner != expect || dropped != other || map.canonical(kind, dropped) != winner {
            return false;
        }
        match map.bind_or_collapse(codec, kind, dropped, remote.clone(), prefer) {
            BindOutcome::Existing(id) if id == winner => {}
            _ => return false,
        }
        winner
    } else {
        match map.bind_or_collapse(codec, kind, optimistic, remote.clone(), prefer) {
            BindOutcome::Existing(id) if id == optimistic => optimistic,
            _ => return false,
        }
    };
    match map.bind_or_collapse(codec, kind, winner, remote.clone(), prefer) {
        BindOutcome::Existing(id) if id == winner => {}
        _ => return false,
    }
    match map.resolve_or_mint(codec, kind, remote) {
        BindOutcome::Existing(id) if id == winner => {}
        _ => return false,
    }
    match map.require_remote(codec, kind, winner) {
        Ok(got) if codec.i64(&got) == Some(remote_raw) => {}
        _ => return false,
    }
    matches!(
        map.require_remote(codec, kind, optimistic),
        Ok(got) if codec.i64(&got) == Some(remote_raw)
    )
}

fn chain_late_ack() -> bool {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(3);
    let winner_b = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(80);
    let dropped_a = match map.resolve_or_mint(&codec, kind, remote.clone()) {
        BindOutcome::Minted(id) => id,
        _ => return false,
    };
    if !matches!(
        map.bind_or_collapse(&codec, kind, winner_b, remote.clone(), |id, _| id),
        BindOutcome::Collapsed { .. }
    ) {
        return false;
    }
    let winner_c = map.mint_local::<()>(kind);
    if !matches!(
        map.bind_or_collapse(&codec, kind, winner_c, remote.clone(), |id, _| id),
        BindOutcome::Collapsed { .. }
    ) {
        return false;
    }
    match map.bind_or_collapse(&codec, kind, dropped_a, remote.clone(), |id, _| id) {
        BindOutcome::Existing(id) if id == winner_c => {}
        _ => return false,
    }
    for local in [dropped_a, winner_b, winner_c] {
        match map.require_remote(&codec, kind, local) {
            Ok(got) if codec.i64(&got) == Some(80) => {}
            _ => return false,
        }
    }
    map.len() == 1
}
