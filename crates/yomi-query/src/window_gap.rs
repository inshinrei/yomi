use yomi_storage::{PageScan, StorageError};

use crate::rows::QueryRows;
use crate::window::{Gap, Hot, Island, ListWindow, order_of};

/// Seed the hole from the surviving island bounds after a jump.
///
/// `newer_lo` is the oldest stored row of the retained latest island, not
/// `nth_newest(page_size)`. A short latest page still leaves the hole.
pub(crate) fn seed_gap(window: &mut ListWindow) {
    window.gap = None;
    let Some(newer_lo) = window.latest_lo else {
        return;
    };
    let Some(older_hi) = max_before(window, newer_lo) else {
        return;
    };
    if older_hi >= newer_lo {
        return;
    }
    window.gap = Some(Gap { older_hi, newer_lo });
}

pub(crate) fn recompute_gap<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
) -> Result<(), StorageError> {
    let Some(gap) = window.gap else {
        return Ok(());
    };
    let Some(next) = edges_from_islands(gap.newer_lo, gap.older_hi, |visit| {
        visit_stored(window, visit);
    }) else {
        window.gap = None;
        return Ok(());
    };
    window.gap = probe_closed(window, rows, next)?;
    Ok(())
}

/// Island edges after a membership change.
///
/// `newer_floor` is the low end of the newer island and `older_ceil` is the
/// high end of the older island. A deleted boundary shrinks that island.
/// Rows between the edges stay in the hole.
pub(crate) fn edges_from_islands(
    newer_floor: (u64, u64),
    older_ceil: (u64, u64),
    visit: impl FnOnce(&mut dyn FnMut((u64, u64))),
) -> Option<Gap> {
    let mut newer_lo = None;
    let mut older_hi = None;
    visit(&mut |order| {
        if order >= newer_floor && newer_lo.is_none_or(|held| order < held) {
            newer_lo = Some(order);
        }
        if order <= older_ceil && older_hi.is_none_or(|held| order > held) {
            older_hi = Some(order);
        }
    });
    match (older_hi, newer_lo) {
        (Some(older_hi), Some(newer_lo)) if older_hi < newer_lo => Some(Gap { older_hi, newer_lo }),
        _ => None,
    }
}

pub(crate) fn probe_closed<R: QueryRows + ?Sized>(
    window: &ListWindow,
    rows: &R,
    gap: Gap,
) -> Result<Option<Gap>, StorageError> {
    let mut next = None;
    rows.visit_page_stamps(
        window.kind,
        window.parent,
        PageScan::NewerThan {
            rank: gap.older_hi.0,
            local: gap.older_hi.1,
        },
        1,
        &mut |local, rank, _| next = Some((rank, local)),
    )?;
    if next == Some(gap.newer_lo) {
        Ok(None)
    } else {
        Ok(Some(gap))
    }
}

fn visit_stored(window: &ListWindow, visit: &mut dyn FnMut((u64, u64))) {
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        visit(order_of(hot[slot], key));
    }
}

pub(crate) fn island_ends(window: &ListWindow, island: Island) -> Option<((u64, u64), (u64, u64))> {
    let mut lo: Option<(u64, u64)> = None;
    let mut hi: Option<(u64, u64)> = None;
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        if !in_island(island, hot[slot], key) {
            continue;
        }
        let current = order_of(hot[slot], key);
        if lo.is_none_or(|held| current < held) {
            lo = Some(current);
        }
        if hi.is_none_or(|held| current > held) {
            hi = Some(current);
        }
    }
    Some((lo?, hi?))
}

pub(crate) fn in_island(island: Island, hot: Hot, local: u64) -> bool {
    let order = order_of(hot, local);
    match island {
        Island::All => true,
        Island::Older(gap) => order <= gap.older_hi,
        Island::Newer(gap) => order >= gap.newer_lo,
    }
}

pub(crate) fn record_latest_lo(window: &mut ListWindow) {
    window.latest_lo = min_key(window);
}

fn max_before(window: &ListWindow, newer_lo: (u64, u64)) -> Option<(u64, u64)> {
    max_where(window, |order| order < newer_lo)
}

fn max_where(window: &ListWindow, keep: impl Fn((u64, u64)) -> bool) -> Option<(u64, u64)> {
    let mut best: Option<(u64, u64)> = None;
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        let current = order_of(hot[slot], key);
        if keep(current) && best.is_none_or(|held| current > held) {
            best = Some(current);
        }
    }
    best
}

fn min_where(window: &ListWindow, keep: impl Fn((u64, u64)) -> bool) -> Option<(u64, u64)> {
    let mut best: Option<(u64, u64)> = None;
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        let current = order_of(hot[slot], key);
        if keep(current) && best.is_none_or(|held| current < held) {
            best = Some(current);
        }
    }
    best
}

fn min_key(window: &ListWindow) -> Option<(u64, u64)> {
    min_where(window, |_| true)
}
