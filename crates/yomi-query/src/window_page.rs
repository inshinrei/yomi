use yomi_storage::{PageScan, StorageError};

use crate::rows::QueryRows;
use crate::window::{EvictionEdge, Hot, ListWindow, PageRequest, key_of, page_limit};
use crate::window_gap::seed_gap;
use crate::window_load::{
    clear_table, cursor_rank, drop_key, evict_n, fill_buf, latest_island, retain_latest_island,
};
use crate::window_plan::{plan_anchor_gap, plan_gap, planned_at_tail};

pub(crate) fn apply_page<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    req: PageRequest,
) -> Result<(), StorageError> {
    match req {
        PageRequest::Latest { limit } => apply_latest(window, rows, page_limit(window.spec, limit)),
        PageRequest::OlderThan { cursor, limit } => {
            apply_cursor(window, rows, cursor, page_limit(window.spec, limit), false)
        }
        PageRequest::NewerThan { cursor, limit } => {
            apply_cursor(window, rows, cursor, page_limit(window.spec, limit), true)
        }
        PageRequest::AroundAnchor {
            anchor,
            before,
            after,
        } => apply_anchor(window, rows, anchor, before, after),
    }
}

fn apply_latest<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    limit: u16,
) -> Result<(), StorageError> {
    fill_buf(window, rows, PageScan::Latest, u32::from(limit))?;
    stage_load(window, rows)?;
    window.follow_latest = true;
    window.latest_limit = limit;
    window.gap = None;
    window.latest_lo = None;
    window.edge = EvictionEdge::EvictOldest;
    commit_sync(window);
    Ok(())
}

fn apply_cursor<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    cursor: u64,
    limit: u16,
    newer: bool,
) -> Result<(), StorageError> {
    let rank = cursor_rank(window, rows, cursor)?;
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
    stage_load(window, rows)?;
    let edge = if newer {
        EvictionEdge::EvictOldest
    } else {
        EvictionEdge::EvictNewestFirst
    };
    let gap = plan_gap(window, rows, edge, (rank, cursor), newer)?;
    let follow = if newer {
        gap.is_none() && planned_at_tail(window, rows, edge)?
    } else {
        false
    };
    window.edge = edge;
    if !newer {
        window.follow_latest = false;
    }
    commit_ingest(window);
    window.gap = gap;
    if newer {
        window.follow_latest = follow;
    }
    Ok(())
}

fn apply_anchor<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    anchor: yomi_id::EntityKey,
    before: u16,
    after: u16,
) -> Result<(), StorageError> {
    if anchor.kind != window.kind {
        return Err(StorageError::Constraint);
    }
    let Some((rank, rev)) = rows.entity_order(anchor)? else {
        return Ok(());
    };
    if let Some(parent) = window.parent
        && rows.entity_parent(anchor)? != Some(parent)
    {
        return Err(StorageError::Constraint);
    }
    fill_buf(
        window,
        rows,
        PageScan::OlderThan {
            rank,
            local: anchor.local_raw,
        },
        u32::from(before),
    )?;
    window.older_buf.clear();
    window.older_buf.extend_from_slice(&window.load_buf);
    fill_buf(
        window,
        rows,
        PageScan::NewerThan {
            rank,
            local: anchor.local_raw,
        },
        u32::from(after),
    )?;
    window.newer_buf.clear();
    window.newer_buf.extend_from_slice(&window.load_buf);
    let keep_latest = latest_island(window);
    if keep_latest.is_none() {
        fill_buf(
            window,
            rows,
            PageScan::Latest,
            u32::from(window.spec.page_size.min(window.spec.painted_cap)),
        )?;
    }
    stage_anchor(window, rows, anchor.local_raw, rank, rev, keep_latest)?;
    let gap = plan_anchor_gap(window, rows, anchor.local_raw, rank, keep_latest)?;
    window.follow_latest = false;
    window.edge = window.spec.eviction;
    commit_anchor(window, anchor.local_raw, rank, rev, keep_latest);
    window.gap = gap;
    Ok(())
}

fn stage_load<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
) -> Result<(), StorageError> {
    ensure_stage(window, window.load_buf.len());
    for index in 0..window.load_buf.len() {
        let (local, rank, rev) = window.load_buf[index];
        if unchanged(window, local, rank, rev) {
            window.stage[index].clear();
            continue;
        }
        let Some(stamp) =
            rows.entity_row_into(key_of(window.kind, local), &mut window.stage[index])?
        else {
            return Err(StorageError::Corrupt);
        };
        window.load_buf[index].2 = stamp;
    }
    Ok(())
}

fn stage_anchor<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    anchor: u64,
    rank: u64,
    rev: u64,
    keep_latest: Option<u64>,
) -> Result<(), StorageError> {
    let latest_len = if keep_latest.is_none() {
        window.load_buf.len()
    } else {
        0
    };
    let total = 1 + window.older_buf.len() + window.newer_buf.len() + latest_len;
    ensure_stage(window, total);
    let mut slot = 0;
    stage_one(window, rows, slot, anchor, rank, rev)?;
    slot += 1;
    for index in 0..window.older_buf.len() {
        let (local, rank, rev) = window.older_buf[index];
        stage_one(window, rows, slot, local, rank, rev)?;
        slot += 1;
    }
    for index in 0..window.newer_buf.len() {
        let (local, rank, rev) = window.newer_buf[index];
        stage_one(window, rows, slot, local, rank, rev)?;
        slot += 1;
    }
    if keep_latest.is_none() {
        for index in 0..window.load_buf.len() {
            let (local, rank, rev) = window.load_buf[index];
            stage_one(window, rows, slot, local, rank, rev)?;
            slot += 1;
        }
    }
    Ok(())
}

fn stage_one<R: QueryRows + ?Sized>(
    window: &mut ListWindow,
    rows: &R,
    slot: usize,
    local: u64,
    rank: u64,
    rev: u64,
) -> Result<(), StorageError> {
    if unchanged(window, local, rank, rev) {
        window.stage[slot].clear();
        return Ok(());
    }
    let Some(stamp) = rows.entity_row_into(key_of(window.kind, local), &mut window.stage[slot])?
    else {
        return Err(StorageError::Corrupt);
    };
    let _ = stamp;
    Ok(())
}

fn ensure_stage(window: &mut ListWindow, len: usize) {
    while window.stage.len() < len {
        window.stage.push(Vec::new());
    }
}

fn unchanged(window: &ListWindow, local: u64, rank: u64, rev: u64) -> bool {
    window
        .table
        .get_hot(&local)
        .is_some_and(|hot| hot.rank == rank && hot.rev == rev)
}

fn commit_sync(window: &mut ListWindow) {
    window.scan_gen = window.scan_gen.wrapping_add(1);
    let mark = window.scan_gen;
    for index in 0..window.load_buf.len() {
        let (local, rank, rev) = window.load_buf[index];
        commit_one(window, index, local, rank, rev);
        if let Some(hot) = window.table.get_hot_mut(&local) {
            hot.seen = mark;
        }
    }
    window.key_buf.clear();
    let keys = window.table.keys_slice();
    let hot = window.table.hot_slice();
    for (slot, key) in keys.iter().copied().enumerate() {
        if hot[slot].seen != mark {
            window.key_buf.push(key);
        }
    }
    for index in 0..window.key_buf.len() {
        let local = window.key_buf[index];
        drop_key(window, local);
    }
}

fn commit_ingest(window: &mut ListWindow) {
    let mut fresh = 0usize;
    for index in 0..window.load_buf.len() {
        if window.table.get_hot(&window.load_buf[index].0).is_none() {
            fresh += 1;
        }
    }
    let room = window.table.capacity().saturating_sub(window.table.len());
    if fresh > room {
        evict_n(window, fresh - room);
    }
    for index in 0..window.load_buf.len() {
        let (local, rank, rev) = window.load_buf[index];
        commit_one(window, index, local, rank, rev);
    }
}

fn commit_anchor(
    window: &mut ListWindow,
    anchor: u64,
    rank: u64,
    rev: u64,
    keep_latest: Option<u64>,
) {
    if keep_latest.is_none() {
        clear_table(window);
    } else {
        retain_latest_island(window, keep_latest);
        crate::window_gap::record_latest_lo(window);
    }
    let mut slot = 0;
    commit_one(window, slot, anchor, rank, rev);
    slot += 1;
    for index in 0..window.older_buf.len() {
        let (local, rank, rev) = window.older_buf[index];
        commit_one(window, slot, local, rank, rev);
        slot += 1;
    }
    for index in 0..window.newer_buf.len() {
        let (local, rank, rev) = window.newer_buf[index];
        commit_one(window, slot, local, rank, rev);
        slot += 1;
    }
    if keep_latest.is_none() {
        window.latest_lo = window
            .load_buf
            .iter()
            .map(|&(local, rank, _)| (rank, local))
            .min();
        for index in 0..window.load_buf.len() {
            let (local, rank, rev) = window.load_buf[index];
            commit_one(window, slot, local, rank, rev);
            slot += 1;
        }
    }
    seed_gap(window);
}

fn commit_one(window: &mut ListWindow, slot: usize, local: u64, rank: u64, rev: u64) {
    if unchanged(window, local, rank, rev) {
        return;
    }
    if window.table.get_hot(&local).is_some() {
        if let Some(hot) = window.table.get_hot_mut(&local) {
            hot.rank = rank;
            hot.rev = rev;
        }
        if let Some(cold) = window.table.get_cold_mut(&local) {
            cold.clear();
            cold.extend_from_slice(&window.stage[slot]);
        }
        return;
    }
    if window.table.len() >= window.table.capacity() {
        evict_n(window, 1);
    }
    let cold = core::mem::take(&mut window.stage[slot]);
    let inserted = window.table.insert(
        local,
        Hot {
            rank,
            rev,
            painted: false,
            painted_rev: 0,
            seen: 0,
        },
        cold,
    );
    debug_assert!(inserted.is_ok());
}
