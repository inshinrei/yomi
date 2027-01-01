use yomi_core::WorkingSet;
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::SmallVec;
use yomi_storage::StorageError;

use crate::QueryId;
use crate::delta::{Delta, Row};
use crate::rows::QueryRows;
use crate::spec::QuerySpec;

/// Painted membership cap until F-031 windows. At the cap the engine keeps the
/// first `MEMBERSHIP_CAP` rows in `(rank, local)` order and drops the rest.
/// A later row enters only when a kept row leaves.
pub const MEMBERSHIP_CAP: usize = 256;

#[derive(Clone, Debug, Default)]
pub(crate) struct Painted {
    pub(crate) primed: bool,
    pub(crate) ids: Vec<u64>,
    hashes: Vec<u64>,
}

pub(crate) struct LiveRow {
    pub(crate) local: u64,
    hash: u64,
    bytes: Vec<u8>,
}

impl Painted {
    pub(crate) fn clear(&mut self) {
        self.primed = false;
        self.ids.clear();
        self.hashes.clear();
    }

    pub(crate) fn commit(&mut self, live: &[LiveRow]) {
        self.primed = true;
        self.ids.clear();
        self.hashes.clear();
        self.ids.extend(live.iter().map(|row| row.local));
        self.hashes.extend(live.iter().map(|row| row.hash));
    }
}

pub(crate) fn load_live(
    spec: QuerySpec,
    ws: &WorkingSet,
    rows: &dyn QueryRows,
) -> Result<Vec<LiveRow>, StorageError> {
    match spec {
        QuerySpec::Key { key } => load_keyed(ws, rows, key),
        QuerySpec::List { kind, parent } => load_list(ws, rows, kind, parent),
    }
}

pub(crate) fn diff_delta(
    query_id: QueryId,
    version: u64,
    painted: &Painted,
    live: &[LiveRow],
) -> Option<Delta> {
    let mut upserted = Vec::new();
    let mut removed = SmallVec::<[u64; 8]>::new();
    for id in &painted.ids {
        if live.iter().all(|row| row.local != *id) {
            removed.push(*id);
        }
    }
    for row in live {
        match painted.ids.iter().position(|id| *id == row.local) {
            Some(index) if painted.hashes[index] == row.hash => {}
            _ => upserted.push(Row {
                local: row.local,
                value: row.bytes.clone(),
            }),
        }
    }
    let survivors_prev: Vec<u64> = painted
        .ids
        .iter()
        .copied()
        .filter(|id| live.iter().any(|row| row.local == *id))
        .collect();
    let survivors_new: Vec<u64> = live
        .iter()
        .map(|row| row.local)
        .filter(|id| painted.ids.contains(id))
        .collect();
    let order_changed = survivors_prev != survivors_new;
    let live_ids: Vec<u64> = live.iter().map(|row| row.local).collect();
    let first = !painted.primed;
    if !first && upserted.is_empty() && removed.is_empty() && !order_changed {
        return None;
    }
    let order = if order_changed || (first && !live_ids.is_empty()) {
        Some(live_ids)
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

fn load_keyed(
    ws: &WorkingSet,
    rows: &dyn QueryRows,
    key: EntityKey,
) -> Result<Vec<LiveRow>, StorageError> {
    let bytes = if let Some(row) = ws.get(key) {
        Some(row.payload().to_vec())
    } else {
        rows.entity_bytes(key)?
    };
    Ok(match bytes {
        Some(bytes) => vec![LiveRow {
            local: key.local_raw,
            hash: hash_bytes(&bytes),
            bytes,
        }],
        None => Vec::new(),
    })
}

fn load_list(
    ws: &WorkingSet,
    rows: &dyn QueryRows,
    kind: EntityKind,
    parent: Option<EntityKey>,
) -> Result<Vec<LiveRow>, StorageError> {
    let mut listed = rows.list_kind(kind)?;
    if let Some(parent) = parent {
        listed.retain(|row| row.parent == Some(parent));
    }
    listed.sort_by_key(|row| (row.rank, row.local));
    listed.truncate(MEMBERSHIP_CAP);
    let mut live = Vec::with_capacity(listed.len());
    for mut row in listed {
        let key = EntityKey {
            kind,
            local_raw: row.local,
        };
        if let Some(cached) = ws.get(key) {
            row.bytes = cached.payload().to_vec();
        }
        live.push(LiveRow {
            local: row.local,
            hash: hash_bytes(&row.bytes),
            bytes: row.bytes,
        });
    }
    Ok(live)
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash ^ (bytes.len() as u64)
}
