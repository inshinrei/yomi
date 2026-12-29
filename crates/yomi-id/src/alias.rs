use alloc::collections::VecDeque;

use hashbrown::HashMap;

use crate::hash::IdBuildHasher;
use crate::map::{ALIAS_CAP, IdMap};

#[derive(Clone)]
pub(crate) struct Alias {
    pub(crate) kind: u16,
    pub(crate) dropped: u64,
    pub(crate) winner: u64,
}

pub(crate) fn remember(map: &mut IdMap, kind: u16, dropped: u64, winner: u64) {
    let winner = map.canonical_raw(kind, winner);
    if dropped == winner {
        return;
    }
    retarget(map, kind, dropped, winner);
    map.ring
        .retain(|alias| !(alias.kind == kind && alias.dropped == dropped));
    map.alias.insert((kind, dropped), winner);
    map.ring.push_back(Alias {
        kind,
        dropped,
        winner,
    });
    while map.ring.len() > ALIAS_CAP {
        let Some(old) = map.ring.pop_front() else {
            break;
        };
        if map.alias.get(&(old.kind, old.dropped)).copied() == Some(old.winner) {
            map.alias.remove(&(old.kind, old.dropped));
        }
    }
}

fn retarget(map: &mut IdMap, kind: u16, from: u64, to: u64) {
    if from == to {
        return;
    }
    for ((key_kind, _), winner) in &mut map.alias {
        if *key_kind == kind && *winner == from {
            *winner = to;
        }
    }
    for alias in &mut map.ring {
        if alias.kind == kind && alias.winner == from {
            alias.winner = to;
        }
    }
}

pub(crate) type AliasMap = HashMap<(u16, u64), u64, IdBuildHasher>;
pub(crate) type AliasRing = VecDeque<Alias>;
