use yomi_id::{EntityKey, EntityKind};
use yomi_storage::{PageScan, StorageError, StoreRead};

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

/// Committed storage reads. Drain membership, `rev`, and bytes come from these
/// methods.
pub trait QueryRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError>;

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, StorageError>;

    fn list_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<ListedRow>, StorageError>;

    /// Fill `out` with the stored payload and return the rev stamp.
    /// The default reads `entity_rev` and `entity_bytes`.
    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        let Some(rev) = self.entity_rev(key)? else {
            return Ok(None);
        };
        match self.entity_bytes(key)? {
            Some(bytes) => {
                out.clear();
                out.extend_from_slice(&bytes);
                Ok(Some(rev))
            }
            None => Ok(None),
        }
    }

    /// Visit at most `limit` stored rows in `(rank, local)` order.
    /// The default walks `list_entities`.
    fn visit_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), StorageError> {
        for row in self.list_entities(kind, parent, limit)? {
            visit(row.local, row.rev, &row.bytes);
        }
        Ok(())
    }

    /// Visit at most `limit` `(local, rev)` stamps in `(rank, local)` order.
    /// The default walks `visit_entities` and ignores payload bytes.
    fn visit_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64),
    ) -> Result<(), StorageError> {
        self.visit_entities(kind, parent, limit, &mut |local, rev, _bytes| {
            visit(local, rev);
        })
    }

    /// `(rank, rev)` for one stored row.
    fn entity_order(&self, key: EntityKey) -> Result<Option<(u64, u64)>, StorageError>;

    /// Visit at most `limit` `(local, rank, rev)` stamps for a keyset page.
    fn visit_page_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        scan: PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError>;

    /// Stored parent of one row. Parent windows reject a foreign anchor with this.
    fn entity_parent(&self, key: EntityKey) -> Result<Option<EntityKey>, StorageError>;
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

    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        StoreRead::entity_row_into(self, key.kind.0, key.local_raw, out)
    }

    fn visit_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        StoreRead::visit_entities(self, kind.0, parent, limit, visit)
    }

    fn visit_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64),
    ) -> Result<(), StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        StoreRead::visit_stamps(self, kind.0, parent, limit, visit)
    }

    fn entity_order(&self, key: EntityKey) -> Result<Option<(u64, u64)>, StorageError> {
        StoreRead::entity_order(self, key.kind.0, key.local_raw)
    }

    fn visit_page_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        scan: PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        StoreRead::visit_page_stamps(self, kind.0, parent, scan, limit, visit)
    }

    fn entity_parent(&self, key: EntityKey) -> Result<Option<EntityKey>, StorageError> {
        Ok(
            StoreRead::entity_parent(self, key.kind.0, key.local_raw)?.map(|(kind, local)| {
                EntityKey {
                    kind: EntityKind(kind),
                    local_raw: local,
                }
            }),
        )
    }
}
