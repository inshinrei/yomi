use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};

/// Live-query cap. Matches the inline `DirtyBitset<4>` width reserved for F-028.
pub const MAX_QUERIES: usize = 256;

/// Dirty-query percent above which drain would re-query every live query.
///
/// B5 measured no crossover at 40, 200, or 5,000 rows: interest lookup is
/// tens of nanoseconds, and a full re-query never beat dirty-only drain.
/// `100` means drain never switches. Values are clamped to `1..=100`.
pub const IVM_FULL_REQUERY_DIRTY_PERCENT: u8 = 100;

/// Clamp a dirty-percent cutoff to the B5 range.
pub const fn clamp_ivm_dirty_percent(percent: u8) -> u8 {
    if percent == 0 {
        1
    } else if percent > 100 {
        100
    } else {
        percent
    }
}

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
