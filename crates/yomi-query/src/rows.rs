use yomi_id::{EntityKey, EntityKind};
use yomi_storage::{StorageError, StoreRead};

/// One stored list member. `rank` is the sort key; the default order is
/// `(rank, local)` ascending. Until F-031 adds window cursors, hosts that have
/// no separate rank set `rank = local`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedRow {
    pub local: u64,
    pub parent: Option<EntityKey>,
    pub rank: u64,
    pub bytes: Vec<u8>,
}

/// Storage fallback when the WorkingSet does not hold the row.
///
/// `StoreRead` has no kind scan yet, so the blanket impl returns an empty list.
/// Callers that materialize list queries supply `list_kind`. F-031 windows will
/// read through a real store scan.
pub trait QueryRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError>;

    fn list_kind(&self, kind: EntityKind) -> Result<Vec<ListedRow>, StorageError>;
}

impl<T: StoreRead + ?Sized> QueryRows for T {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        StoreRead::entity_bytes(self, key.kind.0, key.local_raw)
    }

    fn list_kind(&self, _kind: EntityKind) -> Result<Vec<ListedRow>, StorageError> {
        Ok(Vec::new())
    }
}
