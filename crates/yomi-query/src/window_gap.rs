use yomi_storage::{PageScan, StorageError};

use crate::rows::QueryRows;
use crate::window::{Gap, Hot, Island, ListWindow, order_of};

pub(crate) fn seed_gap(window: &mut ListWindow) {
    window.gap = None;
    let Some(newer_lo) = nth_newest(window, usize::from(window.spec.page_size)) else {
        return;
    };
    let Some(older_hi) = max_before(window, newer_lo) else {
        return;
    };
    window.gap = Some(Gap { older_hi, newer_lo });
}

pub(crate) fn recompute_gap<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
) -> Result<(), StorageError> {
    let Some(gap) = window.gap else {
        return Ok(());
    };
    let Some(older_hi) = refresh_older_hi(window, gap) else {
        window.gap = None;
        return Ok(());
    };
    let Some(newer_lo) = refresh_newer_lo(window, gap) else {
        window.gap = None;
        return Ok(());
    };
    let Some(hot) = window.table.get_hot(&older_hi).copied() else {
        window.gap = None;
        return Ok(());
    };
    let Some(newer_hot) = window.table.get_hot(&newer_lo).copied() else {
        window.gap = None;
        return Ok(());
    };
    if order_of(hot, older_hi) >= order_of(newer_hot, newer_lo) {
        window.gap = None;
        return Ok(());
    }
    let mut next = None;
    rows.visit_page_stamps(
        window.kind,
        window.parent,
        PageScan::NewerThan {
            rank: hot.rank,
            local: older_hi,
        },
        1,
        &mut |local, _, _| next = Some(local),
    )?;
    if next == Some(newer_lo) {
        window.gap = None;
    } else {
        window.gap = Some(Gap { older_hi, newer_lo });
    }
    Ok(())
}

pub(crate) fn island_ends(window: &ListWindow, island: Island) -> Option<((u64, u64), (u64, u64))> {
    let mut lo: Option<(u64, u64)> = None;
    let mut hi: Option<(u64, u64)> = None;
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        if !in_island(window, island, hot[slot], key) {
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

pub(crate) fn in_island(window: &ListWindow, island: Island, hot: Hot, local: u64) -> bool {
    let order = order_of(hot, local);
    match island {
        Island::All => true,
        Island::Older(gap) => window
            .table
            .get_hot(&gap.older_hi)
            .is_some_and(|held| order <= order_of(*held, gap.older_hi)),
        Island::Newer(gap) => window
            .table
            .get_hot(&gap.newer_lo)
            .is_some_and(|held| order >= order_of(*held, gap.newer_lo)),
    }
}

fn nth_newest(window: &ListWindow, n: usize) -> Option<u64> {
    let tail = max_key(window)?;
    let mut bound = order_of(*window.table.get_hot(&tail)?, tail);
    let mut local = tail;
    for _ in 1..n {
        let mut next: Option<(u64, u64)> = None;
        let keys = window.table.keys_slice();
        let hot = window.table.hot_slice();
        for (slot, key) in keys.iter().copied().enumerate() {
            let current = order_of(hot[slot], key);
            if current < bound && next.is_none_or(|held| current > held) {
                next = Some(current);
            }
        }
        let Some(next) = next else {
            break;
        };
        bound = next;
        local = next.1;
    }
    Some(local)
}

fn max_before(window: &ListWindow, newer_lo: u64) -> Option<u64> {
    let newer = window.table.get_hot(&newer_lo).copied()?;
    let cut = order_of(newer, newer_lo);
    max_where(window, |order| order < cut)
}

fn refresh_older_hi(window: &ListWindow, gap: Gap) -> Option<u64> {
    let cut = window
        .table
        .get_hot(&gap.newer_lo)
        .map(|hot| order_of(*hot, gap.newer_lo))?;
    max_where(window, |order| order < cut)
}

fn refresh_newer_lo(window: &ListWindow, gap: Gap) -> Option<u64> {
    let cut = window
        .table
        .get_hot(&gap.older_hi)
        .map(|hot| order_of(*hot, gap.older_hi))?;
    let mut best: Option<(u64, u64)> = None;
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        let current = order_of(hot[slot], key);
        if current > cut && best.is_none_or(|held| current < held) {
            best = Some(current);
        }
    }
    best.map(|(_, local)| local)
}

fn max_where(window: &ListWindow, keep: impl Fn((u64, u64)) -> bool) -> Option<u64> {
    let mut best: Option<(u64, u64)> = None;
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        let current = order_of(hot[slot], key);
        if keep(current) && best.is_none_or(|held| current > held) {
            best = Some(current);
        }
    }
    best.map(|(_, local)| local)
}

fn max_key(window: &ListWindow) -> Option<u64> {
    max_where(window, |_| true)
}
