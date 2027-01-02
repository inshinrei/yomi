use yomi_storage::{PageScan, StorageError};

use crate::rows::QueryRows;
use crate::window::{EvictionEdge, Gap, ListWindow, order_of};

pub(crate) fn plan_gap<R: QueryRows + ?Sized>(
    window: &ListWindow,
    rows: &R,
    edge: EvictionEdge,
) -> Result<Option<Gap>, StorageError> {
    let Some(gap) = window.gap else {
        return Ok(None);
    };
    let Some(older_hi) = planned_max(window, edge, |order| order < gap.newer_lo) else {
        return Ok(None);
    };
    let Some(newer_lo) = planned_min(window, edge, |order| order > gap.older_hi) else {
        return Ok(None);
    };
    if older_hi >= newer_lo {
        return Ok(None);
    }
    probe_gap(window, rows, Some(Gap { older_hi, newer_lo }))
}

pub(crate) fn plan_anchor_gap<R: QueryRows + ?Sized>(
    window: &ListWindow,
    rows: &R,
    anchor: u64,
    rank: u64,
    keep_latest: Option<u64>,
) -> Result<Option<Gap>, StorageError> {
    let latest_lo = if keep_latest.is_some() {
        retained_lo(window, keep_latest)
    } else {
        window
            .load_buf
            .iter()
            .map(|&(local, rank, _)| (rank, local))
            .min()
    };
    let Some(newer_lo) = latest_lo else {
        return Ok(None);
    };
    let mut older_hi = None;
    consider_anchor_orders(window, anchor, rank, keep_latest, |order| {
        if order < newer_lo && older_hi.is_none_or(|held| order > held) {
            older_hi = Some(order);
        }
    });
    let Some(older_hi) = older_hi else {
        return Ok(None);
    };
    if older_hi >= newer_lo {
        return Ok(None);
    }
    probe_gap(window, rows, Some(Gap { older_hi, newer_lo }))
}

fn probe_gap<R: QueryRows + ?Sized>(
    window: &ListWindow,
    rows: &R,
    gap: Option<Gap>,
) -> Result<Option<Gap>, StorageError> {
    let Some(gap) = gap else {
        return Ok(None);
    };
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

pub(crate) fn planned_at_tail<R: QueryRows + ?Sized>(
    window: &ListWindow,
    rows: &R,
    edge: EvictionEdge,
) -> Result<bool, StorageError> {
    let mut latest = None;
    rows.visit_page_stamps(
        window.kind,
        window.parent,
        PageScan::Latest,
        1,
        &mut |local, _, _| latest = Some(local),
    )?;
    let Some(local) = latest else {
        return Ok(false);
    };
    Ok(planned_has(window, edge, local))
}

fn planned_has(window: &ListWindow, edge: EvictionEdge, local: u64) -> bool {
    if window.load_buf.iter().any(|row| row.0 == local) {
        return true;
    }
    window.table.get_hot(&local).is_some() && !evicted(window, edge, local)
}

fn evicted(window: &ListWindow, edge: EvictionEdge, local: u64) -> bool {
    let fresh = window
        .load_buf
        .iter()
        .filter(|row| window.table.get_hot(&row.0).is_none())
        .count();
    let room = window.table.capacity().saturating_sub(window.table.len());
    if fresh <= room {
        return false;
    }
    let n = fresh - room;
    let mut worse = 0usize;
    let Some(hot) = window.table.get_hot(&local) else {
        return false;
    };
    let order = order_of(*hot, local);
    let keys = window.table.keys_slice();
    let hots = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        let current = order_of(hots[slot], key);
        let loses = match edge {
            EvictionEdge::EvictOldest => current < order,
            EvictionEdge::EvictNewestFirst => current > order,
        };
        if loses {
            worse += 1;
        }
    }
    worse < n
}

fn planned_max(
    window: &ListWindow,
    edge: EvictionEdge,
    keep: impl Fn((u64, u64)) -> bool,
) -> Option<(u64, u64)> {
    let mut best = None;
    visit_planned(window, edge, |order| {
        if keep(order) && best.is_none_or(|held| order > held) {
            best = Some(order);
        }
    });
    best
}

fn planned_min(
    window: &ListWindow,
    edge: EvictionEdge,
    keep: impl Fn((u64, u64)) -> bool,
) -> Option<(u64, u64)> {
    let mut best = None;
    visit_planned(window, edge, |order| {
        if keep(order) && best.is_none_or(|held| order < held) {
            best = Some(order);
        }
    });
    best
}

fn visit_planned(window: &ListWindow, edge: EvictionEdge, mut visit: impl FnMut((u64, u64))) {
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        if !evicted(window, edge, key) {
            visit(order_of(hot[slot], key));
        }
    }
    for &(local, rank, _) in &window.load_buf {
        if window.table.get_hot(&local).is_none() {
            visit((rank, local));
        }
    }
}

fn retained_lo(window: &ListWindow, latest: Option<u64>) -> Option<(u64, u64)> {
    let latest = latest?;
    let hot = window.table.get_hot(&latest)?;
    let tail = order_of(*hot, latest);
    let keys = window.table.keys_slice();
    let hots = window.table.hot_slice();
    let mut count = 0usize;
    let mut min_kept = None;
    // Count rows at or below the tail, then drop the oldest extras.
    for (slot, key) in keys.iter().copied().enumerate() {
        let order = order_of(hots[slot], key);
        if order <= tail {
            count += 1;
        }
    }
    let drop = count.saturating_sub(usize::from(window.spec.page_size));
    for (slot, key) in keys.iter().copied().enumerate() {
        let order = order_of(hots[slot], key);
        if order > tail {
            continue;
        }
        let mut older = 0usize;
        for (other_slot, other) in keys.iter().copied().enumerate() {
            let other_order = order_of(hots[other_slot], other);
            if other_order <= tail && other_order < order {
                older += 1;
            }
        }
        if older < drop {
            continue;
        }
        if min_kept.is_none_or(|held| order < held) {
            min_kept = Some(order);
        }
    }
    min_kept
}

fn consider_anchor_orders(
    window: &ListWindow,
    anchor: u64,
    rank: u64,
    keep_latest: Option<u64>,
    mut visit: impl FnMut((u64, u64)),
) {
    if let Some(latest) = keep_latest {
        let tail = window
            .table
            .get_hot(&latest)
            .map(|hot| order_of(*hot, latest));
        if let Some(tail) = tail {
            let keys = window.table.keys_slice();
            let hots = window.table.hot_slice();
            let mut count = 0usize;
            for (slot, key) in keys.iter().copied().enumerate() {
                if order_of(hots[slot], key) <= tail {
                    count += 1;
                }
            }
            let drop = count.saturating_sub(usize::from(window.spec.page_size));
            for (slot, key) in keys.iter().copied().enumerate() {
                let order = order_of(hots[slot], key);
                if order > tail {
                    continue;
                }
                let mut older = 0usize;
                for (other_slot, other) in keys.iter().copied().enumerate() {
                    let other_order = order_of(hots[other_slot], other);
                    if other_order <= tail && other_order < order {
                        older += 1;
                    }
                }
                if older >= drop {
                    visit(order);
                }
            }
        }
    }
    visit((rank, anchor));
    for &(local, rank, _) in window.older_buf.iter().chain(window.newer_buf.iter()) {
        visit((rank, local));
    }
    if keep_latest.is_none() {
        for &(local, rank, _) in &window.load_buf {
            visit((rank, local));
        }
    }
}
