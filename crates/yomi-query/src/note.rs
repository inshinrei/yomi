use yomi_id::EntityKey;
use yomi_storage::{StorageError, StoreRead};

use crate::QueryId;
use crate::spec::QuerySpec;

/// One drained subscription event. F-029 replaces this with `Delta<Row>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryNote {
    pub id: QueryId,
    pub spec: QuerySpec,
    /// Current keyed payload. `None` means the key is absent.
    /// List notes leave this empty until F-029 materializes rows.
    pub bytes: Option<Vec<u8>>,
}

/// Storage fallback for keyed replay when the WorkingSet does not hold the row.
pub trait QueryRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError>;
}

impl<T: StoreRead + ?Sized> QueryRows for T {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        StoreRead::entity_bytes(self, key.kind.0, key.local_raw)
    }
}
