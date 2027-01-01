use yomi_core::{ParentWrite, RankWrite};
use yomi_id::EntityKey;

/// One write whose previous stored parent is already known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppliedOp {
    pub key: EntityKey,
    pub write: ParentWrite,
    pub rank: RankWrite,
    pub previous: Option<EntityKey>,
    pub delete: bool,
}

impl AppliedOp {
    /// Payload edit that leaves parent, rank, and membership in place.
    pub(crate) const fn patch(self) -> bool {
        !self.delete
            && matches!(self.write, ParentWrite::Keep)
            && matches!(self.rank, RankWrite::Keep)
    }
}
