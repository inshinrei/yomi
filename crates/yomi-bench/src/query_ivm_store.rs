#![cfg(all(not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_id::{EntityKey, EntityKind};
use yomi_query::QueryRows;

pub(crate) struct StoreRows<'a>(pub(crate) &'a dyn yomi_storage::StoreRead);

impl QueryRows for StoreRows<'_> {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, yomi_storage::StorageError> {
        self.0.entity_bytes(key.kind.0, key.local_raw)
    }

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, yomi_storage::StorageError> {
        self.0.entity_rev(key.kind.0, key.local_raw)
    }

    fn list_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<yomi_query::ListedRow>, yomi_storage::StorageError> {
        QueryRows::list_entities(self.0, kind, parent, limit)
    }

    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, yomi_storage::StorageError> {
        self.0.entity_row_into(key.kind.0, key.local_raw, out)
    }

    fn visit_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_entities(kind.0, parent, limit, visit)
    }

    fn visit_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_stamps(kind.0, parent, limit, visit)
    }

    fn entity_order(
        &self,
        key: EntityKey,
    ) -> Result<Option<(u64, u64)>, yomi_storage::StorageError> {
        self.0.entity_order(key.kind.0, key.local_raw)
    }

    fn visit_page_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        scan: yomi_storage::PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_page_stamps(kind.0, parent, scan, limit, visit)
    }

    fn entity_parent(
        &self,
        key: EntityKey,
    ) -> Result<Option<EntityKey>, yomi_storage::StorageError> {
        Ok(self
            .0
            .entity_parent(key.kind.0, key.local_raw)?
            .map(|(kind, local)| EntityKey {
                kind: EntityKind(kind),
                local_raw: local,
            }))
    }
}

#[allow(clippy::disallowed_methods)]
pub(crate) fn clock() -> std::time::Instant {
    std::time::Instant::now()
}

pub(crate) fn elapsed_ns(start: std::time::Instant) -> u64 {
    u64::try_from(clock().saturating_duration_since(start).as_nanos()).unwrap_or(u64::MAX)
}

pub(crate) struct Scratch {
    path: PathBuf,
}

impl Scratch {
    #[allow(clippy::disallowed_methods)]
    pub(crate) fn create(tag: &str) -> Self {
        let mut path = std::env::temp_dir();
        path.push(format!("yomi-b5-{tag}-{}", std::process::id()));
        remove_db(&path);
        Self { path }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        remove_db(&self.path);
    }
}

#[allow(clippy::disallowed_methods)]
fn remove_db(path: &Path) {
    let _ = std::fs::remove_file(path);
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let _ = std::fs::remove_file(&wal);
    let mut shm = path.as_os_str().to_os_string();
    shm.push("-shm");
    let _ = std::fs::remove_file(&shm);
}
