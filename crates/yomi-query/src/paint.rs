use yomi_id::{EntityKey, EntityKind};
use yomi_prim::SmallVec;
use yomi_storage::StorageError;

use crate::QueryId;
use crate::delta::{Delta, Row};
use crate::rows::QueryRows;
use crate::spec::QuerySpec;

/// Painted membership cap until F-031 windows. The painted set is the first
/// `MEMBERSHIP_CAP` rows in `(rank, local)` order. A new row that sorts inside
/// that prefix evicts the current tail.
pub const MEMBERSHIP_CAP: usize = 256;

/// Reuse `live` slots so a steady-state drain keeps payload capacity.
pub(crate) fn recycle_live(live: &mut Vec<LiveRow>, used: usize) {
    live.truncate(used);
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Painted {
    pub(crate) primed: bool,
    pub(crate) ids: Vec<u64>,
    stamps: Vec<u64>,
    by_local: Vec<(u64, usize)>,
}

#[derive(Clone)]
pub(crate) struct LiveRow {
    pub(crate) local: u64,
    pub(crate) stamp: u64,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct DrainScratch {
    pub(crate) live: Vec<LiveRow>,
    live_by_local: Vec<(u64, usize)>,
    survivors_prev: Vec<u64>,
    survivors_new: Vec<u64>,
}

impl Painted {
    pub(crate) fn clear(&mut self) {
        self.primed = false;
        self.ids.clear();
        self.stamps.clear();
        self.by_local.clear();
    }

    pub(crate) fn commit(&mut self, live: &[LiveRow]) {
        self.primed = true;
        self.ids.clear();
        self.stamps.clear();
        self.by_local.clear();
        for (index, row) in live.iter().enumerate() {
            self.ids.push(row.local);
            self.stamps.push(row.stamp);
            self.by_local.push((row.local, index));
        }
        self.by_local.sort_unstable_by_key(|(local, _)| *local);
    }

    fn index_of(&self, local: u64) -> Option<usize> {
        self.by_local
            .binary_search_by_key(&local, |(held, _)| *held)
            .ok()
            .map(|slot| self.by_local[slot].1)
    }

    fn unchanged(&self, local: u64, stamp: u64) -> bool {
        self.primed
            && self
                .index_of(local)
                .is_some_and(|index| self.stamps[index] == stamp)
    }
}

impl DrainScratch {
    fn reset_diff(&mut self) {
        self.live_by_local.clear();
        self.survivors_prev.clear();
        self.survivors_new.clear();
    }
}

pub(crate) fn load_live<R: QueryRows + ?Sized>(
    spec: QuerySpec,
    rows: &R,
    painted: &Painted,
    live: &mut Vec<LiveRow>,
) -> Result<(), StorageError> {
    match spec {
        QuerySpec::Key { key } => load_keyed(rows, key, live),
        QuerySpec::List { kind, parent } => load_list(rows, kind, parent, painted, live),
        QuerySpec::Window { .. } => Ok(()),
    }
}

pub(crate) fn diff_delta(
    query_id: QueryId,
    version: u64,
    painted: &Painted,
    scratch: &mut DrainScratch,
) -> Option<Delta> {
    scratch.reset_diff();
    for (index, row) in scratch.live.iter().enumerate() {
        scratch.live_by_local.push((row.local, index));
    }
    scratch
        .live_by_local
        .sort_unstable_by_key(|(local, _)| *local);

    let mut upserted = Vec::new();
    let mut removed = SmallVec::<[u64; 8]>::new();
    for id in &painted.ids {
        if lookup(&scratch.live_by_local, *id).is_none() {
            removed.push(*id);
        }
    }
    for row in &scratch.live {
        match painted.index_of(row.local) {
            Some(index) if painted.stamps[index] == row.stamp => {}
            _ => upserted.push(Row {
                local: row.local,
                value: row.bytes.clone(),
            }),
        }
    }
    scratch.survivors_prev.clear();
    for id in &painted.ids {
        if lookup(&scratch.live_by_local, *id).is_some() {
            scratch.survivors_prev.push(*id);
        }
    }
    scratch.survivors_new.clear();
    for row in &scratch.live {
        if painted.index_of(row.local).is_some() {
            scratch.survivors_new.push(row.local);
        }
    }
    let order_changed = scratch.survivors_prev != scratch.survivors_new;
    let first = !painted.primed;
    if !first && upserted.is_empty() && removed.is_empty() && !order_changed {
        return None;
    }
    let order = if order_changed || (first && !scratch.live.is_empty()) {
        Some(scratch.live.iter().map(|row| row.local).collect())
    } else {
        None
    };
    Some(Delta {
        query_id,
        version,
        order,
        upserted,
        removed,
    })
}

fn lookup(index: &[(u64, usize)], local: u64) -> Option<usize> {
    index
        .binary_search_by_key(&local, |(held, _)| *held)
        .ok()
        .map(|slot| index[slot].1)
}

fn live_slot(live: &mut Vec<LiveRow>, index: usize) -> &mut LiveRow {
    if index == live.len() {
        live.push(LiveRow {
            local: 0,
            stamp: 0,
            bytes: Vec::new(),
        });
    }
    &mut live[index]
}

fn load_keyed<R: QueryRows + ?Sized>(
    rows: &R,
    key: EntityKey,
    live: &mut Vec<LiveRow>,
) -> Result<(), StorageError> {
    // Membership, rev, and bytes come from committed storage.
    let slot = live_slot(live, 0);
    let Some(rev) = rows.entity_row_into(key, &mut slot.bytes)? else {
        recycle_live(live, 0);
        return Ok(());
    };
    slot.local = key.local_raw;
    slot.stamp = rev;
    recycle_live(live, 1);
    Ok(())
}

fn load_list<R: QueryRows + ?Sized>(
    rows: &R,
    kind: EntityKind,
    parent: Option<EntityKey>,
    painted: &Painted,
    live: &mut Vec<LiveRow>,
) -> Result<(), StorageError> {
    // Phase 1 reads the membership prefix as `(local, rev)` only. Phase 2
    // fetches bytes for new or changed rows in that same read snapshot.
    let mut used = 0;
    rows.visit_stamps(kind, parent, MEMBERSHIP_CAP as u32, &mut |local, rev| {
        let slot = live_slot(live, used);
        slot.local = local;
        slot.stamp = rev;
        slot.bytes.clear();
        used += 1;
    })?;
    recycle_live(live, used);
    for row in live.iter_mut() {
        if painted.unchanged(row.local, row.stamp) {
            continue;
        }
        let key = EntityKey {
            kind,
            local_raw: row.local,
        };
        let Some(rev) = rows.entity_row_into(key, &mut row.bytes)? else {
            return Err(StorageError::Corrupt);
        };
        row.stamp = rev;
    }
    Ok(())
}
