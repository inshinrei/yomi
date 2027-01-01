use yomi_core::ParentWrite;
use yomi_id::EntityKey;

/// One write whose previous stored parent is already known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppliedOp {
    pub key: EntityKey,
    pub write: ParentWrite,
    pub previous: Option<EntityKey>,
}
