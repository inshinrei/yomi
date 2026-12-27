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

pub trait StoragePort {
    fn durability_mode(&self) -> DurabilityMode;
    fn run_migrations(&mut self, current: u32, steps: &[Migration]) -> Result<(), StorageError>;
    fn write_tx<R>(
        &mut self,
        body: impl FnOnce(&mut dyn IdWrite) -> Result<R, StorageError>,
    ) -> Result<R, StorageError>;
    fn read_tx<R>(
        &self,
        body: impl FnOnce(&dyn IdRead) -> Result<R, StorageError>,
    ) -> Result<R, StorageError>;
    fn quiesce(&mut self, deadline_ms: u64) -> Result<(), StorageError>;
}
