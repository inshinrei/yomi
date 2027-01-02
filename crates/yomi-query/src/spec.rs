use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};

use crate::window::WindowSpec;

/// Live-query cap. Matches the inline `DirtyBitset<4>` width reserved for F-028.
pub const MAX_QUERIES: usize = 256;

/// Calibrated dirty-query threshold for switching from IVM to full re-query.
///
/// B5 (`docs/b5-query-ivm.md`) found no crossover at 40, 200, or 5,000 rows
/// with 10 active queries. Dirty-only drain never switches to full re-query.
pub const REQUERY_DIRTY_THRESHOLD: Option<u16> = None;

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
    /// Live list window. Caps and eviction live in `WindowSpec`.
    Window {
        kind: EntityKind,
        parent: Option<EntityKey>,
        spec: WindowSpec,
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
