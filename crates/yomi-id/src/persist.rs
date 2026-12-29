use alloc::string::String;
use alloc::vec::Vec;

use crate::EntityKey;

/// Storage failure seen by the codec edge. Hosts map this onto their own error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersistError {
    Constraint,
    Corrupt,
    Io,
}

/// Remote columns. Conversion to and from `RemoteId` stays behind `CodecCap`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteCols {
    pub shape: u8,
    pub parent_kind: u16,
    pub parent_local: u64,
    pub remote_int: i64,
    pub remote_text: String,
}

/// Reads the persisted issued-local high-water mark.
pub trait HighWater {
    fn high_water(&mut self) -> Result<u64, PersistError>;
}

/// Map operations a codec may call while decoding. Disk-backed views load
/// stored holders before `IdMap` decides.
pub trait IdDecode {
    fn resolve_or_mint<T: Copy>(
        &mut self,
        cap: &crate::CodecCap,
        kind: crate::EntityKind,
        remote: crate::RemoteId<T>,
    ) -> Result<crate::BindOutcome<T>, PersistError>;

    fn bind_or_collapse<T, F>(
        &mut self,
        cap: &crate::CodecCap,
        kind: crate::EntityKind,
        optimistic: crate::LocalId<T>,
        remote: crate::RemoteId<T>,
        prefer_visible: F,
    ) -> Result<crate::BindOutcome<T>, PersistError>
    where
        T: Copy,
        F: Fn(crate::LocalId<T>, crate::LocalId<T>) -> crate::LocalId<T>;
}

/// Narrow identity persistence. `yomi-storage` implements this for a transaction.
pub trait IdPersist: HighWater {
    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<RemoteCols>, PersistError>;
    fn id_by_remote(&mut self, kind: u16, remote: &RemoteCols)
    -> Result<Option<u64>, PersistError>;
    fn insert_id(&mut self, kind: u16, local: u64, remote: &RemoteCols)
    -> Result<(), PersistError>;
    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, PersistError>;
    fn alias_winner(&mut self, kind: u16, dropped: u64) -> Result<Option<u64>, PersistError>;
    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), PersistError>;
    fn retarget_alias(&mut self, kind: u16, from: u64, to: u64) -> Result<(), PersistError>;
    fn scoped_children(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<Vec<(u16, u64, i64)>, PersistError>;
    fn rewrite_outbox_local(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), PersistError>;
    fn evict_alias(&mut self) -> Result<(), PersistError>;
}

/// One transaction that can persist ids and park or wake waiters.
pub trait EdgeTx: IdPersist + WaitPort {}

impl<T: IdPersist + WaitPort> EdgeTx for T {}

/// Park and wake. The outbox implements this with `EntityKey` only.
pub trait WaitPort {
    fn park(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        dep: EntityKey,
    ) -> Result<ParkWrite, PersistError>;
    fn wake(&mut self, dep: EntityKey) -> Result<usize, PersistError>;
    fn prepare_send(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        is_create: fn(u16) -> bool,
    ) -> Result<SendPrep, PersistError>;
    fn row_pending(&mut self, seq_id: u64) -> Result<bool, PersistError>;
}

/// Result of the single pre-send lease read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendPrep {
    Stale,
    Acked,
    Ready(crate::LocalId<()>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParkWrite {
    Applied,
    Stale,
}

const _: () = {
    assert!(core::mem::size_of::<PersistError>() == 1);
    assert!(core::mem::align_of::<PersistError>() == 1);
    assert!(core::mem::size_of::<ParkWrite>() == 1);
    assert!(core::mem::align_of::<ParkWrite>() == 1);
};

#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    assert!(core::mem::size_of::<RemoteCols>() == 48);
    assert!(core::mem::align_of::<RemoteCols>() == 8);
};

#[cfg(target_arch = "wasm32")]
const _: () = {
    assert!(core::mem::size_of::<RemoteCols>() == 32);
    assert!(core::mem::align_of::<RemoteCols>() == 8);
};
