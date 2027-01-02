use yomi_storage::{PageScan, StorageError};

use crate::rows::QueryRows;
use crate::window::{EvictionEdge, Hot, Island, ListWindow, key_of, order_of};
use crate::window_gap::recompute_gap;

pub(crate) fn refresh<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
) -> Result<(), StorageError> {
    if window.follow_latest {
        load_latest(window, rows, window.latest_limit.max(1))?;
    } else if let Some(gap) = window.gap {
        refresh_island(window, rows, Island::Older(gap))?;
        refresh_island(window, rows, Island::Newer(gap))?;
        recompute_gap(window, rows)?;
    } else {
        refresh_island(window, rows, Island::All)?;
    }
    Ok(())
}

fn load_latest<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    limit: u16,
) -> Result<(), StorageError> {
    window.follow_latest = true;
    window.latest_limit = limit;
    window.gap = None;
    window.latest_lo = None;
    window.edge = EvictionEdge::EvictOldest;
    fill_buf(window, rows, PageScan::Latest, u32::from(limit))?;
    sync_from_buf(window, rows, Island::All)
}

pub(crate) fn cursor_rank<R: QueryRows + ?Sized>(
    window: &ListWindow,
    rows: &R,
    cursor: u64,
) -> Result<u64, StorageError> {
    if let Some(hot) = window.table.get_hot(&cursor) {
        return Ok(hot.rank);
    }
    if let Some((rank, _)) = rows.entity_order(key_of(window.kind, cursor))? {
        return Ok(rank);
    }
    Err(StorageError::Constraint)
}

pub(crate) fn latest_island(window: &ListWindow) -> Option<u64> {
    let mut best: Option<(u64, u64)> = None;
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        let current = order_of(hot[slot], key);
        if best.is_none_or(|held| current > held) {
            best = Some(current);
        }
    }
    best.map(|(_, local)| local)
}

pub(crate) fn retain_latest_island(window: &mut ListWindow, latest: Option<u64>) {
    let Some(latest) = latest else {
        return;
    };
    let Some(hot) = window.table.get_hot(&latest).copied() else {
        return;
    };
    let tail = order_of(hot, latest);
    window.key_buf.clear();
    let keys = window.table.keys_slice();
    let hots = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        if order_of(hots[slot], key) <= tail {
            window.key_buf.push(key);
        }
    }
    window.key_buf.sort_unstable_by_key(|local| {
        window
            .table
            .get_hot(local)
            .map(|hot| order_of(*hot, *local))
            .unwrap_or((0, *local))
    });
    let keep = usize::from(window.spec.page_size);
    if window.key_buf.len() > keep {
        let drop = window.key_buf.len() - keep;
        for index in 0..drop {
            let local = window.key_buf[index];
            drop_key(window, local);
        }
    }
}

pub(crate) fn fill_buf<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    scan: PageScan,
    limit: u32,
) -> Result<(), StorageError> {
    window.load_buf.clear();
    let limit = limit.min(window.load_buf.capacity() as u32);
    rows.visit_page_stamps(
        window.kind,
        window.parent,
        scan,
        limit,
        &mut |local, rank, rev| {
            debug_assert!(window.load_buf.len() < window.load_buf.capacity());
            window.load_buf.push((local, rank, rev));
        },
    )
}

fn refresh_island<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    island: Island,
) -> Result<(), StorageError> {
    let Some((lo, hi)) = crate::window_gap::island_ends(window, island) else {
        return Ok(());
    };
    fill_buf(
        window,
        rows,
        PageScan::Between {
            lo_rank: lo.0,
            lo_local: lo.1,
            hi_rank: hi.0,
            hi_local: hi.1,
        },
        window.spec.store_cap,
    )?;
    sync_from_buf(window, rows, island)
}

fn sync_from_buf<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    island: Island,
) -> Result<(), StorageError> {
    window.scan_gen = window.scan_gen.wrapping_add(1);
    let mark = window.scan_gen;
    for index in 0..window.load_buf.len() {
        let (local, rank, rev) = window.load_buf[index];
        ingest_one(window, rows, local, rank, rev)?;
        if let Some(hot) = window.table.get_hot_mut(&local) {
            hot.seen = mark;
        }
    }
    window.key_buf.clear();
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        if crate::window_gap::in_island(island, hot[slot], key) && hot[slot].seen != mark {
            window.key_buf.push(key);
        }
    }
    for index in 0..window.key_buf.len() {
        let local = window.key_buf[index];
        drop_key(window, local);
    }
    Ok(())
}

fn ingest_one<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    local: u64,
    rank: u64,
    rev: u64,
) -> Result<(), StorageError> {
    if window
        .table
        .get_hot(&local)
        .is_some_and(|hot| hot.rank == rank && hot.rev == rev)
    {
        return Ok(());
    }
    if window.table.get_hot(&local).is_some() {
        let Some(stamp) = rows.entity_row_into(key_of(window.kind, local), &mut window.payload)?
        else {
            return Err(StorageError::Corrupt);
        };
        if let Some(hot) = window.table.get_hot_mut(&local) {
            hot.rank = rank;
            hot.rev = stamp;
        }
        if let Some(cold) = window.table.get_cold_mut(&local) {
            cold.clear();
            cold.extend_from_slice(&window.payload);
        }
        return Ok(());
    }
    if window.table.len() >= window.table.capacity() {
        evict_n(window, 1);
    }
    let Some(stamp) = rows.entity_row_into(key_of(window.kind, local), &mut window.payload)? else {
        return Err(StorageError::Corrupt);
    };
    let cold = core::mem::take(&mut window.payload);
    window.payload = core::mem::take(&mut window.spare);
    let inserted = window.table.insert(
        local,
        Hot {
            rank,
            rev: stamp,
            painted: false,
            painted_rev: 0,
            seen: 0,
        },
        cold,
    );
    debug_assert!(inserted.is_ok());
    if inserted.is_err() {
        return Err(StorageError::Corrupt);
    }
    Ok(())
}

pub(crate) fn evict_n(window: &mut ListWindow, n: usize) {
    if n == 0 || window.table.is_empty() {
        return;
    }
    let n = n.min(window.table.len());
    window.scratch.slots.clear();
    for slot in 0..window.table.len() {
        window.scratch.slots.push(slot);
    }
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    let oldest = matches!(window.edge, EvictionEdge::EvictOldest);
    window
        .scratch
        .slots
        .select_nth_unstable_by(n - 1, |&a, &b| {
            let left = order_of(hot[a], keys[a]);
            let right = order_of(hot[b], keys[b]);
            if oldest {
                left.cmp(&right)
            } else {
                right.cmp(&left)
            }
        });
    window.key_buf.clear();
    for index in 0..n {
        let slot = window.scratch.slots[index];
        window.key_buf.push(window.table.keys_slice()[slot]);
    }
    for index in 0..window.key_buf.len() {
        let local = window.key_buf[index];
        drop_key(window, local);
    }
}

pub(crate) fn drop_key(window: &mut ListWindow, local: u64) {
    if let Some((_, _, cold)) = window.table.remove(&local) {
        window.spare = cold;
    }
}

pub(crate) fn clear_table(window: &mut ListWindow) {
    window.key_buf.clear();
    window.key_buf.extend_from_slice(window.table.keys_slice());
    for index in 0..window.key_buf.len() {
        let local = window.key_buf[index];
        drop_key(window, local);
    }
}
