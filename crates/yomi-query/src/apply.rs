use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};
use yomi_storage::{StorageError, StorageTx};

use crate::engine::QueryEngine;

/// Entity rows the apply step reads and writes.
pub trait EntityRows {
    fn put_entity(
        &mut self,
        kind: u16,
        local: u64,
        bytes: &[u8],
        parent: Option<(u16, u64)>,
    ) -> Result<(), StorageError>;
    fn delete_entity(&mut self, kind: u16, local: u64) -> Result<(), StorageError>;
    fn entity_parent(&mut self, kind: u16, local: u64) -> Result<Option<(u16, u64)>, StorageError>;
}

impl<T: StorageTx + ?Sized> EntityRows for T {
    fn put_entity(
        &mut self,
        kind: u16,
        local: u64,
        bytes: &[u8],
        parent: Option<(u16, u64)>,
    ) -> Result<(), StorageError> {
        StorageTx::put_entity(self, kind, local, bytes, parent)
    }

    fn delete_entity(&mut self, kind: u16, local: u64) -> Result<(), StorageError> {
        StorageTx::delete_entity(self, kind, local)
    }

    fn entity_parent(&mut self, kind: u16, local: u64) -> Result<Option<(u16, u64)>, StorageError> {
        StorageTx::entity_parent(self, kind, local)
    }
}

/// Apply a core write batch, then mark queries.
///
/// No production host applies `DbWriteBatch` yet. `yomi-query` is the first
/// crate that can see both `DbOp` and `StorageTx`, so every later host goes
/// through this step. It reads the stored parent in the same transaction
/// before the row changes, then notes the engine with that old parent.
pub fn apply_and_note<T: EntityRows + ?Sized>(
    tx: &mut T,
    engine: &mut QueryEngine,
    ops: &[DbOp],
) -> Result<(), StorageError> {
    for op in ops {
        apply_one(tx, engine, op)?;
    }
    Ok(())
}

fn apply_one<T: EntityRows + ?Sized>(
    tx: &mut T,
    engine: &mut QueryEngine,
    op: &DbOp,
) -> Result<(), StorageError> {
    match op {
        DbOp::Put { key, parent, bytes } => {
            let stored = read_parent(tx, *key)?;
            tx.put_entity(
                key.kind.0,
                key.local_raw,
                bytes,
                parent.map(|value| (value.kind.0, value.local_raw)),
            )?;
            engine.note_applied(*key, *parent, stored);
            Ok(())
        }
        DbOp::Delete { key, parent } => {
            let stored = read_parent(tx, *key)?;
            tx.delete_entity(key.kind.0, key.local_raw)?;
            engine.note_applied(*key, stored.or(*parent), None);
            Ok(())
        }
    }
}

fn read_parent<T: EntityRows + ?Sized>(
    tx: &mut T,
    key: EntityKey,
) -> Result<Option<EntityKey>, StorageError> {
    Ok(tx
        .entity_parent(key.kind.0, key.local_raw)?
        .map(|(kind, local)| EntityKey {
            kind: EntityKind(kind),
            local_raw: local,
        }))
}
