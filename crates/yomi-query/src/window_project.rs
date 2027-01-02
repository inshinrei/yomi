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
    let mut next_ids = Vec::with_capacity(window.scratch.slots.len());
    let mut next_stamps = Vec::with_capacity(window.scratch.slots.len());
    let mut upserted = Vec::new();
    #[cfg(test)]
    {
        window.cold_reads = 0;
        window.phase2_rows = 0;
    }
    for &slot in &window.scratch.slots {
        let local = window.table.keys_slice()[slot];
        let stamp = window.table.hot_slice()[slot].rev;
        next_ids.push(local);
        next_stamps.push(stamp);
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
        if !next_ids.contains(id) {
            removed.push(*id);
        }
    }
    let order_changed = window.painted != next_ids;
    let first = !window.primed;
    if !first && upserted.is_empty() && removed.is_empty() && !order_changed {
        window.painted = next_ids;
        window.stamps = next_stamps;
        return None;
    }
    window.version = window.version.saturating_add(1);
    let order = if order_changed || (first && !next_ids.is_empty()) {
        Some(next_ids.clone())
    } else {
        None
    };
    window.painted = next_ids;
    window.stamps = next_stamps;
    window.primed = true;
    Some(Delta {
        query_id: window.query_id,
        version: window.version,
        order,
        upserted,
        removed,
    })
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
            .painted
            .iter()
            .position(|held| *held == local)
            .is_some_and(|index| window.stamps[index] == stamp)
}
