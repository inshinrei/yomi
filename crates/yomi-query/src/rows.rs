use yomi_id::{EntityKey, EntityKind};
use yomi_storage::{StorageError, StoreRead};

/// One stored list member. `rank` is the persisted sort key.
/// Default order is `(rank, local)` ascending. `rev` bumps on every Put.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedRow {
    pub local: u64,
    pub parent: Option<EntityKey>,
    pub rank: u64,
    pub rev: u64,
    pub bytes: Vec<u8>,
}

/// Storage fallback when the WorkingSet does not hold the row.
pub trait QueryRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError>;

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, StorageError>;

    fn list_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<ListedRow>, StorageError>;
}

impl<T: StoreRead + ?Sized> QueryRows for T {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        StoreRead::entity_bytes(self, key.kind.0, key.local_raw)
    }

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, StorageError> {
        StoreRead::entity_rev(self, key.kind.0, key.local_raw)
    }

    fn list_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<ListedRow>, StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        let rows = StoreRead::list_entities(self, kind.0, parent, limit)?;
        Ok(rows
            .into_iter()
            .map(|row| ListedRow {
                local: row.local,
                parent: row.parent.map(|(kind, local)| EntityKey {
                    kind: EntityKind(kind),
                    local_raw: local,
                }),
                rank: row.rank,
                rev: row.rev,
                bytes: row.bytes,
            })
            .collect())
    }
}
