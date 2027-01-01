use crate::error::StorageError;
use crate::port::StorageTx;

/// How a stored entity parent changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EntityParentWrite {
    #[default]
    Keep,
    Set {
        kind: u16,
        local: u64,
    },
    Clear,
}

/// How a stored entity rank changes. Keep preserves the stored rank.
/// A new row with Keep defaults to `local`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EntityRankWrite {
    #[default]
    Keep,
    Set(u64),
}

/// Storage-level write. `yomi-storage` cannot see core `DbOp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityWriteOp<'a> {
    Put {
        kind: u16,
        local: u64,
        parent: EntityParentWrite,
        rank: EntityRankWrite,
        bytes: &'a [u8],
    },
    Delete {
        kind: u16,
        local: u64,
    },
}

/// Parent stored before this op ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredParent {
    pub previous: Option<(u16, u64)>,
}

/// Read the old parent, then write or delete the row.
///
/// The callback receives the previous stored parent so a host can note queries
/// without a second read. No allocation.
pub fn apply_entity_ops(
    tx: &mut dyn StorageTx,
    ops: &[EntityWriteOp<'_>],
    mut note: impl FnMut(&EntityWriteOp<'_>, StoredParent),
) -> Result<(), StorageError> {
    for op in ops {
        let previous = match *op {
            EntityWriteOp::Put { kind, local, .. } | EntityWriteOp::Delete { kind, local } => {
                tx.entity_parent(kind, local)?
            }
        };
        match *op {
            EntityWriteOp::Put {
                kind,
                local,
                parent,
                rank,
                bytes,
            } => tx.put_entity(kind, local, bytes, parent, rank)?,
            EntityWriteOp::Delete { kind, local } => tx.delete_entity(kind, local)?,
        }
        note(op, StoredParent { previous });
    }
    Ok(())
}
