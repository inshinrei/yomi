use yomi_storage::{PageScan, StorageError};

use crate::rows::QueryRows;
use crate::window::{
    EvictionEdge, Gap, Hot, ListWindow, PageRequest, key_of, order_of, page_limit,
};

pub(crate) fn apply_page<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    req: PageRequest,
) -> Result<(), StorageError> {
    match req {
        PageRequest::Latest { limit } => load_latest(window, rows, page_limit(window.spec, limit)),
        PageRequest::OlderThan { cursor, limit } => {
            window.follow_latest = false;
            window.edge = EvictionEdge::EvictNewestFirst;
            load_cursor(window, rows, cursor, page_limit(window.spec, limit), false)
        }
        PageRequest::NewerThan { cursor, limit } => {
            window.edge = EvictionEdge::EvictOldest;
            load_cursor(window, rows, cursor, page_limit(window.spec, limit), true)?;
            if window.follow_latest {
                window.follow_latest = at_tail(window, rows)?;
            }
            Ok(())
        }
        PageRequest::AroundAnchor {
            anchor,
            before,
            after,
        } => load_anchor(window, rows, anchor.local_raw, before, after),
    }?;
    if matches!(req, PageRequest::AroundAnchor { .. }) || window.gap.is_some() {
        recompute_gap(window, rows)?;
    }
    Ok(())
}

pub(crate) fn refresh<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
) -> Result<(), StorageError> {
    window.key_buf.clear();
    window.key_buf.extend_from_slice(window.table.keys_slice());
    for index in 0..window.key_buf.len() {
        let local = window.key_buf[index];
        match rows.entity_order(key_of(window.kind, local))? {
            None => {
                window.table.remove(&local);
            }
            Some((rank, rev)) => {
                let changed = window
                    .table
                    .get_hot(&local)
                    .is_none_or(|hot| hot.rank != rank || hot.rev != rev);
                if changed {
                    ingest_one(window, rows, local, rank, rev)?;
                }
            }
        }
    }
    if window.follow_latest {
        load_latest(window, rows, window.latest_limit.max(1))?;
    } else if window.gap.is_some() {
        recompute_gap(window, rows)?;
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
    window.edge = EvictionEdge::EvictOldest;
    fill_buf(window, rows, PageScan::Latest, u32::from(limit))?;
    replace_with_buf(window, rows)
}

fn load_cursor<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    cursor: u64,
    limit: u16,
    newer: bool,
) -> Result<(), StorageError> {
    let Some((rank, _)) = rows.entity_order(key_of(window.kind, cursor))? else {
        return Ok(());
    };
    let scan = if newer {
        PageScan::NewerThan {
            rank,
            local: cursor,
        }
    } else {
        PageScan::OlderThan {
            rank,
            local: cursor,
        }
    };
    fill_buf(window, rows, scan, u32::from(limit))?;
    ingest_buf(window, rows)
}

fn load_anchor<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    anchor: u64,
    before: u16,
    after: u16,
) -> Result<(), StorageError> {
    window.follow_latest = false;
    window.edge = window.spec.eviction;
    let Some((rank, rev)) = rows.entity_order(key_of(window.kind, anchor))? else {
        return Ok(());
    };
    window.key_buf.clear();
    window.key_buf.extend_from_slice(window.table.keys_slice());
    let keep_latest = latest_island(window);
    fill_buf(
        window,
        rows,
        PageScan::OlderThan {
            rank,
            local: anchor,
        },
        u32::from(before),
    )?;
    let mut older = Vec::with_capacity(window.load_buf.len());
    older.extend_from_slice(&window.load_buf);
    fill_buf(
        window,
        rows,
        PageScan::NewerThan {
            rank,
            local: anchor,
        },
        u32::from(after),
    )?;
    let mut newer = Vec::with_capacity(window.load_buf.len());
    newer.extend_from_slice(&window.load_buf);
    if keep_latest.is_none() {
        clear_table(window);
    } else {
        retain_latest_island(window, keep_latest);
    }
    ingest_one(window, rows, anchor, rank, rev)?;
    window.load_buf.clear();
    window.load_buf.extend_from_slice(&older);
    ingest_buf(window, rows)?;
    window.load_buf.clear();
    window.load_buf.extend_from_slice(&newer);
    ingest_buf(window, rows)?;
    if keep_latest.is_none() {
        fill_buf(
            window,
            rows,
            PageScan::Latest,
            u32::from(window.spec.page_size.min(window.spec.painted_cap)),
        )?;
        ingest_buf(window, rows)?;
    }
    let _ = anchor;
    Ok(())
}

fn latest_island(window: &ListWindow) -> Option<u64> {
    if window.table.is_empty() {
        return None;
    }
    let mut best: Option<(u64, u64)> = None;
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        let order = order_of(hot[slot], key);
        if best.is_none_or(|held| order > held) {
            best = Some(order);
        }
    }
    best.map(|(_, local)| local)
}

fn retain_latest_island(window: &mut ListWindow, latest: Option<u64>) {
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
    // Keep only the newest page_size rows of the previous island.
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
            window.table.remove(&local);
        }
    }
}

fn fill_buf<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    scan: PageScan,
    limit: u32,
) -> Result<(), StorageError> {
    window.load_buf.clear();
    rows.visit_page_stamps(
        window.kind,
        window.parent,
        scan,
        limit,
        &mut |local, rank, rev| {
            if window.load_buf.len() < window.load_buf.capacity() {
                window.load_buf.push((local, rank, rev));
            }
        },
    )
}

fn replace_with_buf<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
) -> Result<(), StorageError> {
    clear_table(window);
    ingest_buf(window, rows)
}

fn ingest_buf<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
) -> Result<(), StorageError> {
    for index in 0..window.load_buf.len() {
        let (local, rank, rev) = window.load_buf[index];
        ingest_one(window, rows, local, rank, rev)?;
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
    let Some(stamp) = rows.entity_row_into(key_of(window.kind, local), &mut window.payload)? else {
        return Err(StorageError::Corrupt);
    };
    while window.table.len() >= window.table.capacity() && window.table.get_hot(&local).is_none() {
        if !evict_one(window) {
            return Ok(());
        }
    }
    let cold = window.payload.clone();
    let _ = window.table.insert(local, Hot { rank, rev: stamp }, cold);
    Ok(())
}

fn evict_one(window: &mut ListWindow) -> bool {
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    if keys.is_empty() {
        return false;
    }
    let mut pick = 0;
    for slot in 1..keys.len() {
        let order = order_of(hot[slot], keys[slot]);
        let held = order_of(hot[pick], keys[pick]);
        let better = match window.edge {
            EvictionEdge::EvictOldest => order < held,
            EvictionEdge::EvictNewestFirst => order > held,
        };
        if better {
            pick = slot;
        }
    }
    let key = keys[pick];
    window.table.remove(&key).is_some()
}

fn clear_table(window: &mut ListWindow) {
    window.key_buf.clear();
    window.key_buf.extend_from_slice(window.table.keys_slice());
    for index in 0..window.key_buf.len() {
        let local = window.key_buf[index];
        window.table.remove(&local);
    }
}

fn recompute_gap<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
) -> Result<(), StorageError> {
    window.gap = None;
    window.key_buf.clear();
    window.key_buf.extend_from_slice(window.table.keys_slice());
    window.key_buf.sort_unstable_by_key(|local| {
        window
            .table
            .get_hot(local)
            .map(|hot| crate::window::order_of(*hot, *local))
            .unwrap_or((0, *local))
    });
    for index in 1..window.key_buf.len() {
        let older = window.key_buf[index - 1];
        let newer = window.key_buf[index];
        let Some((rank, _)) = rows.entity_order(key_of(window.kind, older))? else {
            continue;
        };
        let mut next = None;
        rows.visit_page_stamps(
            window.kind,
            window.parent,
            PageScan::NewerThan { rank, local: older },
            1,
            &mut |local, _, _| next = Some(local),
        )?;
        if next.is_some_and(|local| local != newer) {
            window.gap = Some(Gap {
                older_hi: older,
                newer_lo: newer,
            });
            return Ok(());
        }
    }
    Ok(())
}

fn at_tail<R: QueryRows + ?Sized>(window: &ListWindow, rows: &R) -> Result<bool, StorageError> {
    let mut latest = None;
    rows.visit_page_stamps(
        window.kind,
        window.parent,
        PageScan::Latest,
        1,
        &mut |local, _, _| latest = Some(local),
    )?;
    Ok(latest.is_some_and(|local| window.table.get_hot(&local).is_some()))
}
