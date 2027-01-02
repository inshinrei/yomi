use yomi_prim::SmallVec;

use crate::delta::{Delta, Row};
use crate::window::{EvictionEdge, Hot, ListWindow, order_of};

pub(crate) fn phase1(window: &mut ListWindow) {
    window.scratch.slots.clear();
    let hot = window.table.hot_slice();
    let keys = window.table.keys_slice();
    for slot in 0..hot.len() {
        if in_painted_set(window, hot[slot], keys[slot]) {
            window.scratch.slots.push(slot);
        }
    }
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    window.scratch.slots.sort_unstable_by_key(|&slot| {
        let local = keys[slot];
        order_of(hot[slot], local)
    });
    let cap = usize::from(window.spec.painted_cap);
    if window.scratch.slots.len() > cap {
        match window.edge {
            EvictionEdge::EvictOldest => {
                let drop = window.scratch.slots.len() - cap;
                window.scratch.slots.drain(..drop);
            }
            EvictionEdge::EvictNewestFirst => {
                window.scratch.slots.truncate(cap);
            }
        }
    }
}

pub(crate) fn project(window: &mut ListWindow) -> Option<Delta> {
    phase1(window);
    window.next_painted.clear();
    window.next_stamps.clear();
    window.scan_gen = window.scan_gen.wrapping_add(1);
    let mark = window.scan_gen;
    let mut upserted = Vec::new();
    #[cfg(test)]
    {
        window.cold_reads = 0;
        window.phase2_rows = 0;
    }
    for index in 0..window.scratch.slots.len() {
        let slot = window.scratch.slots[index];
        let local = window.table.keys_slice()[slot];
        let stamp = window.table.hot_slice()[slot].rev;
        window.next_painted.push(local);
        window.next_stamps.push(stamp);
        if let Some(hot) = window.table.get_hot_mut(&local) {
            hot.seen = mark;
        }
        if unchanged(window, local, stamp) {
            continue;
        }
        #[cfg(test)]
        {
            window.cold_reads += 1;
        }
        let Some(bytes) = window.table.cold_at(slot) else {
            continue;
        };
        upserted.push(Row {
            local,
            value: bytes.clone(),
        });
        #[cfg(test)]
        {
            window.phase2_rows += 1;
        }
    }
    debug_assert!(upserted.len() <= usize::from(window.spec.painted_cap));
    let mut removed = SmallVec::<[u64; 8]>::new();
    for id in &window.painted {
        let gone = window.table.get_hot(id).is_none_or(|hot| hot.seen != mark);
        if gone {
            removed.push(*id);
        }
    }
    let order_changed = window.painted != window.next_painted;
    let first = !window.primed;
    if !first && upserted.is_empty() && removed.is_empty() && !order_changed {
        commit_painted(window);
        return None;
    }
    window.version = window.version.saturating_add(1);
    let order = if order_changed || (first && !window.next_painted.is_empty()) {
        Some(window.next_painted.clone())
    } else {
        None
    };
    commit_painted(window);
    Some(Delta {
        query_id: window.query_id,
        version: window.version,
        order,
        upserted,
        removed,
    })
}

fn commit_painted(window: &mut ListWindow) {
    for id in &window.painted {
        if let Some(hot) = window.table.get_hot_mut(id) {
            hot.painted = false;
        }
    }
    core::mem::swap(&mut window.painted, &mut window.next_painted);
    core::mem::swap(&mut window.stamps, &mut window.next_stamps);
    for index in 0..window.painted.len() {
        let local = window.painted[index];
        let stamp = window.stamps[index];
        if let Some(hot) = window.table.get_hot_mut(&local) {
            hot.painted = true;
            hot.painted_rev = stamp;
        }
    }
    window.primed = true;
}

fn in_painted_set(window: &ListWindow, hot: Hot, local: u64) -> bool {
    let Some(gap) = window.gap else {
        return true;
    };
    let order = order_of(hot, local);
    let older = window
        .table
        .get_hot(&gap.older_hi)
        .map(|held| order_of(*held, gap.older_hi));
    let newer = window
        .table
        .get_hot(&gap.newer_lo)
        .map(|held| order_of(*held, gap.newer_lo));
    match (older, newer) {
        (Some(older), Some(newer)) => order <= older || order >= newer,
        _ => true,
    }
}

fn unchanged(window: &ListWindow, local: u64, stamp: u64) -> bool {
    window.primed
        && window
            .table
            .get_hot(&local)
            .is_some_and(|hot| hot.painted && hot.painted_rev == stamp)
}
