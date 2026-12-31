use yomi_id::{EntityKey, EntityKind};

/// Live-query cap. Matches the inline `DirtyBitset<4>` width reserved for F-028.
pub const MAX_QUERIES: usize = 256;

/// Typed subscription. F-028 maps these onto dirty bits; F-029 materializes rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuerySpec {
    List {
        kind: EntityKind,
        parent: Option<EntityKey>,
    },
    Item {
        key: EntityKey,
    },
    Counter {
        key: EntityKey,
    },
    Kv {
        key: EntityKey,
    },
}

/// One WorkingSet mutation. `parent` scopes list queries; keyed queries ignore it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyKey {
    pub key: EntityKey,
    pub parent: Option<EntityKey>,
}

impl QuerySpec {
    pub(crate) fn keyed_key(self) -> Option<EntityKey> {
        match self {
            Self::Item { key } | Self::Counter { key } | Self::Kv { key } => Some(key),
            Self::List { .. } => None,
        }
    }

    pub(crate) fn hits(self, dirty: DirtyKey) -> bool {
        match self {
            Self::List { kind, parent: None } => dirty.key.kind == kind,
            Self::List {
                kind,
                parent: Some(parent),
            } => dirty.key == parent || (dirty.key.kind == kind && dirty.parent == Some(parent)),
            Self::Item { key } | Self::Counter { key } | Self::Kv { key } => dirty.key == key,
        }
    }
}
