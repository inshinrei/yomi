use std::collections::HashMap;

use yomi_id::EntityKey;
use yomi_storage::StorageError;

use crate::EntityRows;

#[derive(Default)]
pub(crate) struct ParentStore {
    rows: HashMap<(u16, u64), Option<(u16, u64)>>,
}

impl EntityRows for ParentStore {
    fn put_entity(
        &mut self,
        kind: u16,
        local: u64,
        _bytes: &[u8],
        parent: Option<(u16, u64)>,
    ) -> Result<(), StorageError> {
        self.rows.insert((kind, local), parent);
        Ok(())
    }

    fn delete_entity(&mut self, kind: u16, local: u64) -> Result<(), StorageError> {
        self.rows.remove(&(kind, local));
        Ok(())
    }

    fn entity_parent(&mut self, kind: u16, local: u64) -> Result<Option<(u16, u64)>, StorageError> {
        Ok(self.rows.get(&(kind, local)).copied().flatten())
    }
}

impl ParentStore {
    pub(crate) fn seed(&mut self, key: EntityKey, parent: EntityKey) {
        self.rows.insert(
            (key.kind.0, key.local_raw),
            Some((parent.kind.0, parent.local_raw)),
        );
    }
}
