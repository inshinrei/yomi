use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};

/// Live-query cap. Matches the inline `DirtyBitset<4>` width reserved for F-028.
pub const MAX_QUERIES: usize = 256;

/// Max Keep/Keep writes recorded before drain falls back to a full dirty scan.
///
/// This is the drain threshold. B5 found no IVM vs full re-query crossover, so
/// drain stays dirty-only. At 5,000 rows and 10 kind lists, patch beat scan
/// through 160 writes (patch median 1.14 ms vs scan 1.32 ms). At 192 writes
/// the medians tied (1.35 ms vs 1.34 ms). At 256 writes scan won (1.38 ms vs
/// 1.78 ms). Above this cap, or when any write is not Keep/Keep, drain scans.
/// Full table: `docs/b5-query-ivm.md`.
pub const PATCH_WRITE_CAP: usize = 160;

/// Typed subscription. Kind-wide lists, parent-scoped lists, and keyed watches map onto dirty bits.
///
/// `Key` is the F-027 keyed watch. Item, counter, and KV/settings names wait
/// until a later task gives them distinct storage or decode rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuerySpec {
    List {
        kind: EntityKind,
        parent: Option<EntityKey>,
    },
    Key {
        key: EntityKey,
    },
}

pub(crate) fn op_key(op: &DbOp) -> EntityKey {
    match op {
        DbOp::Put { key, .. } | DbOp::Delete { key, .. } => *key,
    }
}

pub(crate) fn op_parent_write(op: &DbOp) -> yomi_core::ParentWrite {
    match op {
        DbOp::Put { parent, .. } => *parent,
        DbOp::Delete { .. } => yomi_core::ParentWrite::Keep,
    }
}
