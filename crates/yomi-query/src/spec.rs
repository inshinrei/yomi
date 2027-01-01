use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};

/// Live-query cap. Matches the inline `DirtyBitset<4>` width reserved for F-028.
pub const MAX_QUERIES: usize = 256;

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

impl QuerySpec {
    pub(crate) fn keyed_key(self) -> Option<EntityKey> {
        match self {
            Self::Key { key } => Some(key),
            Self::List { .. } => None,
        }
    }
}

pub(crate) fn op_key(op: &DbOp) -> EntityKey {
    match op {
        DbOp::Put { key, .. } | DbOp::Delete { key, .. } => *key,
    }
}

pub(crate) fn op_parents(op: &DbOp) -> (Option<EntityKey>, Option<EntityKey>) {
    match op {
        DbOp::Put {
            parent,
            previous_parent,
            ..
        } => (*parent, *previous_parent),
        DbOp::Delete { parent, .. } => (*parent, None),
    }
}
