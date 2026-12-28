use alloc::vec::Vec;

use crate::error::{DurabilityMode, StorageError};
use crate::plan::Migration;
use crate::row::{IdRow, RemoteKey};

pub trait IdRead {
    fn id_by_local(&self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError>;
    fn id_by_remote(&self, key: &RemoteKey) -> Result<Option<u64>, StorageError>;
}

pub trait IdWrite {
    fn insert_id(&mut self, row: &IdRow) -> Result<(), StorageError>;
    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, StorageError>;
    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError>;
    fn id_by_remote(&mut self, key: &RemoteKey) -> Result<Option<u64>, StorageError>;
}

pub trait StoreRead: IdRead {
    fn entity_bytes(&self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError>;
    fn outbox_row(&self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError>;
    fn outbox_count(&self) -> Result<u64, StorageError>;
    fn entity_count(&self) -> Result<u64, StorageError>;
}

pub trait StorageTx: IdWrite {
    fn put_entity(&mut self, kind: u16, local: u64, bytes: &[u8]) -> Result<(), StorageError>;
    fn entity_bytes(&mut self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError>;
    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError>;
    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxInsert<'a> {
    pub target_kind: u16,
    pub target_local: u64,
    pub op_kind: u16,
    pub payload: &'a [u8],
    pub now_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    pub seq_id: u64,
    pub target_kind: u16,
    pub target_local: u64,
    pub op_kind: u16,
    pub payload: Vec<u8>,
    pub created_at_ms: u64,
    pub status: u8,
}

pub trait StoragePort {
    fn durability_mode(&self) -> DurabilityMode;
    fn run_migrations(&mut self, current: u32, steps: &[Migration]) -> Result<(), StorageError>;
    fn write_tx<R>(
        &mut self,
        body: impl FnOnce(&mut dyn StorageTx) -> Result<R, StorageError>,
    ) -> Result<R, StorageError>;
    fn read_tx<R>(
        &self,
        body: impl FnOnce(&dyn StoreRead) -> Result<R, StorageError>,
    ) -> Result<R, StorageError>;
    fn quiesce(&mut self, deadline_ms: u64) -> Result<(), StorageError>;
}
