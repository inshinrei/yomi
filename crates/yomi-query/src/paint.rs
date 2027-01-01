use yomi_core::WorkingSet;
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

const WS_STAMP: u64 = 1 << 63;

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
}

impl DrainScratch {
    fn reset(&mut self) {
        self.live.clear();
        self.live_by_local.clear();
        self.survivors_prev.clear();
        self.survivors_new.clear();
    }
}

pub(crate) fn load_live(
    spec: QuerySpec,
    ws: &WorkingSet,
    rows: &dyn QueryRows,
    scratch: &mut DrainScratch,
) -> Result<(), StorageError> {
    scratch.reset();
    match spec {
        QuerySpec::Key { key } => load_keyed(ws, rows, key, scratch),
        QuerySpec::List { kind, parent } => load_list(ws, rows, kind, parent, scratch),
    }
}

pub(crate) fn diff_delta(
    query_id: QueryId,
    version: u64,
    painted: &Painted,
    scratch: &mut DrainScratch,
) -> Option<Delta> {
    scratch.live_by_local.clear();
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

fn load_keyed(
    ws: &WorkingSet,
    rows: &dyn QueryRows,
    key: EntityKey,
    scratch: &mut DrainScratch,
) -> Result<(), StorageError> {
    if let Some(row) = ws.get(key) {
        scratch.live.push(LiveRow {
            local: key.local_raw,
            stamp: row.rev() | WS_STAMP,
            bytes: row.payload().to_vec(),
        });
        return Ok(());
    }
    let Some(bytes) = rows.entity_bytes(key)? else {
        return Ok(());
    };
    let rev = rows.entity_rev(key)?.unwrap_or(0);
    scratch.live.push(LiveRow {
        local: key.local_raw,
        stamp: rev,
        bytes,
    });
    Ok(())
}

fn load_list(
    ws: &WorkingSet,
    rows: &dyn QueryRows,
    kind: EntityKind,
    parent: Option<EntityKey>,
    scratch: &mut DrainScratch,
) -> Result<(), StorageError> {
    // A cached row can lead storage: core step upserts the WorkingSet before
    // the host applies the write. Overlay bytes use the WorkingSet rev, which
    // is a different stamp space from `entity.rev`.
    let listed = rows.list_entities(kind, parent, MEMBERSHIP_CAP as u32)?;
    for row in listed {
        let key = EntityKey {
            kind,
            local_raw: row.local,
        };
        if let Some(cached) = ws.get(key) {
            scratch.live.push(LiveRow {
                local: row.local,
                stamp: cached.rev() | WS_STAMP,
                bytes: cached.payload().to_vec(),
            });
        } else {
            scratch.live.push(LiveRow {
                local: row.local,
                stamp: row.rev,
                bytes: row.bytes,
            });
        }
    }
    Ok(())
}
