use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{DurabilityMode, StorageError};
use crate::plan::Migration;
use crate::row::{IdRow, RemoteKey};
use crate::upload::{UploadInsert, UploadRow};

pub trait IdRead {
    fn id_by_local(&self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError>;
    fn id_by_remote(&self, key: &RemoteKey) -> Result<Option<u64>, StorageError>;
    fn alias_winner(&self, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError>;
    fn id_high_water(&self) -> Result<u64, StorageError>;
}

pub trait IdWrite {
    fn insert_id(&mut self, row: &IdRow) -> Result<(), StorageError>;
    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, StorageError>;
    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError>;
    fn id_by_remote(&mut self, key: &RemoteKey) -> Result<Option<u64>, StorageError>;
    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), StorageError>;
    fn alias_winner(&mut self, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError>;
    fn retarget_alias(&mut self, kind: u16, from: u64, to: u64) -> Result<(), StorageError>;
    fn id_high_water(&mut self) -> Result<u64, StorageError>;
    fn alias_count(&mut self) -> Result<u64, StorageError>;
    fn note_local(&mut self, local: u64) -> Result<(), StorageError>;
    fn scoped_children(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<alloc::vec::Vec<(u16, u64, i64)>, StorageError>;
    fn rewrite_outbox_local(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError>;
    fn evict_alias(&mut self) -> Result<(), StorageError>;
}

/// One scanned list member. `rank` is the persisted sort key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityListRow {
    pub local: u64,
    pub parent: Option<(u16, u64)>,
    pub rank: u64,
    pub rev: u64,
    pub bytes: Vec<u8>,
}

/// Keyset page scan over the v11 `(rank, local_order)` covering indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageScan {
    Latest,
    OlderThan {
        rank: u64,
        local: u64,
    },
    NewerThan {
        rank: u64,
        local: u64,
    },
    Between {
        lo_rank: u64,
        lo_local: u64,
        hi_rank: u64,
        hi_local: u64,
    },
}

pub trait StoreRead: IdRead {
    fn entity_bytes(&self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError>;
    fn entity_parent(&self, kind: u16, local: u64) -> Result<Option<(u16, u64)>, StorageError>;
    fn entity_rev(&self, kind: u16, local: u64) -> Result<Option<u64>, StorageError>;
    /// Bounded list scan in `(rank, local)` order. `limit` is the painted cap.
    fn list_entities(
        &self,
        kind: u16,
        parent: Option<(u16, u64)>,
        limit: u32,
    ) -> Result<Vec<crate::EntityListRow>, StorageError>;
    /// Fill `out` with the stored payload and return the rev stamp.
    /// The default reads `entity_rev` and `entity_bytes`.
    fn entity_row_into(
        &self,
        kind: u16,
        local: u64,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        let Some(rev) = self.entity_rev(kind, local)? else {
            return Ok(None);
        };
        let Some(bytes) = self.entity_bytes(kind, local)? else {
            return Ok(None);
        };
        out.clear();
        out.extend_from_slice(&bytes);
        Ok(Some(rev))
    }
    /// Visit at most `limit` stored rows in `(rank, local)` order.
    /// The default walks `list_entities`.
    fn visit_entities(
        &self,
        kind: u16,
        parent: Option<(u16, u64)>,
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
        kind: u16,
        parent: Option<(u16, u64)>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64),
    ) -> Result<(), StorageError> {
        self.visit_entities(kind, parent, limit, &mut |local, rev, _bytes| {
            visit(local, rev);
        })
    }
    /// `(rank, rev)` for one stored row. Default is a miss.
    fn entity_order(&self, kind: u16, local: u64) -> Result<Option<(u64, u64)>, StorageError> {
        let _ = (kind, local);
        Ok(None)
    }
    /// Visit at most `limit` `(local, rank, rev)` stamps for a keyset page.
    /// Default visits nothing. Native and Web stores override with index scans.
    fn visit_page_stamps(
        &self,
        kind: u16,
        parent: Option<(u16, u64)>,
        scan: PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        let _ = (kind, parent, scan, limit, visit);
        Ok(())
    }
    fn outbox_row(&self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError>;
    fn outbox_state(&self, seq_id: u64) -> Result<Option<OutboxState>, StorageError>;
    fn outbox_count(&self) -> Result<u64, StorageError>;
    fn entity_count(&self) -> Result<u64, StorageError>;
    fn ack_marker(&self, kind: u16, local: u64) -> Result<Option<String>, StorageError>;
    /// Persisted long-poll cursor. The URL carries no session secrets.
    fn poll_url(&self) -> Result<Option<String>, StorageError>;
    fn upload_row(&self, upload_id: u64) -> Result<Option<UploadRow>, StorageError>;
    fn active_uploads(&self) -> Result<Vec<UploadRow>, StorageError>;
}

pub trait StorageTx: IdWrite {
    fn put_entity(
        &mut self,
        kind: u16,
        local: u64,
        bytes: &[u8],
        parent: crate::EntityParentWrite,
        rank: crate::EntityRankWrite,
    ) -> Result<(), StorageError>;
    fn delete_entity(&mut self, kind: u16, local: u64) -> Result<(), StorageError>;
    fn entity_bytes(&mut self, kind: u16, local: u64) -> Result<Option<Vec<u8>>, StorageError>;
    fn entity_parent(&mut self, kind: u16, local: u64) -> Result<Option<(u16, u64)>, StorageError>;
    fn insert_outbox(&mut self, row: &OutboxInsert<'_>) -> Result<u64, StorageError>;
    fn outbox_row(&mut self, seq_id: u64) -> Result<Option<OutboxRow>, StorageError>;
    fn outbox_state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError>;
    fn claim_outbox(
        &mut self,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError>;
    fn fail_outbox(&mut self, fail: &OutboxFail) -> Result<LeaseWrite, StorageError>;
    fn park_outbox(&mut self, park: &OutboxPark) -> Result<LeaseWrite, StorageError>;
    fn wake_outbox(&mut self, waiting_kind: u16, waiting_local: u64)
    -> Result<usize, StorageError>;
    fn prune_outbox_dead_letter(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError>;
    fn put_ack_marker(&mut self, kind: u16, local: u64, marker: &str) -> Result<(), StorageError>;
    fn complete_outbox(&mut self, seq_id: u64, lease_gen: u64) -> Result<LeaseWrite, StorageError>;
    fn lease_ack(&mut self, seq_id: u64, lease_gen: u64) -> Result<Option<LeaseAck>, StorageError>;
    /// Persist the rotated fetch URL in the same `write_tx` as the decoded events.
    fn put_poll_url(&mut self, url: &str) -> Result<(), StorageError>;
    /// Drop the stored poll cursor. The host calls this when resetting the session.
    fn clear_poll_url(&mut self) -> Result<(), StorageError>;
    fn insert_upload(&mut self, row: &UploadInsert<'_>) -> Result<u64, StorageError>;
    fn upload_row(&mut self, upload_id: u64) -> Result<Option<UploadRow>, StorageError>;
    fn active_uploads(&mut self) -> Result<Vec<UploadRow>, StorageError>;
    fn ack_upload(
        &mut self,
        upload_id: u64,
        acked_offset: u64,
        upload_url: Option<&str>,
    ) -> Result<(), StorageError>;
    fn delete_upload(&mut self, upload_id: u64) -> Result<Option<UploadRow>, StorageError>;
    fn set_outbox_parent(
        &mut self,
        seq_id: u64,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<(), StorageError>;
}

/// One lease read plus alias-resolved remote/marker presence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeaseAck {
    pub held: bool,
    pub op_kind: u16,
    pub target_local: u64,
    pub acked: bool,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxState {
    pub seq_id: u64,
    pub target_kind: u16,
    pub target_local: u64,
    pub waiting_kind: Option<u16>,
    pub waiting_local: Option<u64>,
    pub created_at_ms: u64,
    pub lease_until_ms: u64,
    pub next_retry_at_ms: u64,
    pub attempts: u8,
    pub status: u8,
    pub claimable: bool,
    pub lease_gen: u64,
    pub failed_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseWrite {
    Applied,
    Stale,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxClaim {
    pub state: OutboxState,
    pub payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxFail {
    pub seq_id: u64,
    pub status: u8,
    pub attempts: u8,
    pub next_retry_at_ms: u64,
    pub claimable: bool,
    pub lease_gen: u64,
    pub failed_at_ms: u64,
}

/// Lease-fenced park. `waiting_*` are `None` when the dependency is already bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxPark {
    pub seq_id: u64,
    pub lease_gen: u64,
    pub waiting_kind: Option<u16>,
    pub waiting_local: Option<u64>,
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
