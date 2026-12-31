use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};

/// Live-query cap. Matches the inline `DirtyBitset<4>` width reserved for F-028.
pub const MAX_QUERIES: usize = 256;

/// Typed subscription. F-028 maps these onto dirty bits; F-029 materializes rows.
///
/// `Key` is the F-027 keyed watch. Item, counter, and KV/settings names wait
/// until a later task gives them distinct storage or decode rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuerySpec {
    List { kind: EntityKind },
    Key { key: EntityKey },
}

impl QuerySpec {
    pub(crate) fn keyed_key(self) -> Option<EntityKey> {
        match self {
            Self::Key { key } => Some(key),
            Self::List { .. } => None,
        }
    }

    pub(crate) fn hits(self, key: EntityKey) -> bool {
        match self {
            Self::List { kind } => key.kind == kind,
            Self::Key { key: watched } => key == watched,
        }
    }
}

pub(crate) fn op_key(op: &DbOp) -> EntityKey {
    match op {
        DbOp::Put { key, .. } | DbOp::Delete { key } => *key,
    }
}
