use alloc::vec::Vec;

use yomi_id::{
    EntityKey, EntityKind, HighWater, IdPersist, LocalPayload, PersistError, RemoteCols,
};

use crate::error::StorageError;
use crate::port::StorageTx;
use crate::row::{IdRow, RemoteKey, remote_shape};

/// Transaction adapter. The codec edge talks to storage only through [`IdPersist`].
pub struct TxIds<'a> {
    tx: &'a mut dyn StorageTx,
}

impl<'a> TxIds<'a> {
    pub fn new(tx: &'a mut dyn StorageTx) -> Self {
        Self { tx }
    }

    pub fn tx_mut(&mut self) -> &mut dyn StorageTx {
        self.tx
    }
}

impl HighWater for TxIds<'_> {
    fn high_water(&mut self) -> Result<u64, PersistError> {
        self.tx.id_high_water().map_err(map_err)
    }
}

impl IdPersist for TxIds<'_> {
    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<RemoteCols>, PersistError> {
        self.tx
            .id_by_local(kind, local)
            .map(|row| row.map(cols_from_row))
            .map_err(map_err)
    }

    fn id_by_remote(
        &mut self,
        kind: u16,
        remote: &RemoteCols,
    ) -> Result<Option<u64>, PersistError> {
        let key = key_from_cols(kind, remote).map_err(map_err)?;
        self.tx.id_by_remote(&key).map_err(map_err)
    }

    fn insert_id(
        &mut self,
        kind: u16,
        local: u64,
        remote: &RemoteCols,
    ) -> Result<(), PersistError> {
        let row = row_from_cols(kind, local, remote).map_err(map_err)?;
        self.tx.insert_id(&row).map_err(map_err)
    }

    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, PersistError> {
        self.tx.delete_id(kind, local).map_err(map_err)
    }

    fn alias_winner(&mut self, kind: u16, dropped: u64) -> Result<Option<u64>, PersistError> {
        self.tx.alias_winner(kind, dropped).map_err(map_err)
    }

    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), PersistError> {
        self.tx.insert_alias(kind, dropped, winner).map_err(map_err)
    }

    fn retarget_alias(&mut self, kind: u16, from: u64, to: u64) -> Result<(), PersistError> {
        self.tx.retarget_alias(kind, from, to).map_err(map_err)
    }

    fn scoped_children(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<Vec<(u16, u64, i64)>, PersistError> {
        self.tx
            .scoped_children(parent_kind, parent_local)
            .map_err(map_err)
    }

    fn rewrite_outbox_local(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), PersistError> {
        self.tx
            .rewrite_outbox_local(kind, dropped, winner)
            .map_err(map_err)
    }

    fn evict_alias(&mut self) -> Result<(), PersistError> {
        self.tx.evict_alias().map_err(map_err)
    }
}

pub fn persist_err(err: PersistError) -> StorageError {
    match err {
        PersistError::Constraint => StorageError::Constraint,
        PersistError::Corrupt => StorageError::Corrupt,
        PersistError::Io => StorageError::Io,
    }
}

pub fn map_err(err: StorageError) -> PersistError {
    match err {
        StorageError::Constraint => PersistError::Constraint,
        StorageError::Corrupt => PersistError::Corrupt,
        _ => PersistError::Io,
    }
}

/// Result of rewriting dropped locals in a live payload.
pub enum PayloadRewrite {
    Same,
    Bytes(Vec<u8>),
    Pin,
}

pub fn rewrite_payload(
    bytes: &[u8],
    kind: u16,
    dropped: u64,
    winner: u64,
    keep_target: bool,
) -> Result<PayloadRewrite, StorageError> {
    let (op, target, keys) = LocalPayload::decode(bytes).map_err(|_| StorageError::Corrupt)?;
    let mut changed = false;
    let target = if keep_target {
        target
    } else {
        rewrite_key(target, kind, dropped, winner, &mut changed)
    };
    let keys: Vec<EntityKey> = keys
        .into_iter()
        .map(|key| rewrite_key(key, kind, dropped, winner, &mut changed))
        .collect();
    if !changed {
        return Ok(PayloadRewrite::Same);
    }
    match LocalPayload::encode(op, target, &keys) {
        Ok(payload) => Ok(PayloadRewrite::Bytes(payload.as_bytes().to_vec())),
        Err(_) => Ok(PayloadRewrite::Pin),
    }
}

pub fn payload_refs(bytes: &[u8], kind: u16, local: u64) -> Result<bool, StorageError> {
    let mut found = false;
    payload_keys(bytes, |key_kind, key_local| {
        found |= key_kind == kind && key_local == local;
    })?;
    Ok(found)
}

/// Visit the payload target and every dependency key.
pub fn payload_keys(bytes: &[u8], mut visit: impl FnMut(u16, u64)) -> Result<(), StorageError> {
    let (_, target) = LocalPayload::walk(bytes, |key| visit(key.kind.0, key.local_raw))
        .map_err(|_| StorageError::Corrupt)?;
    visit(target.kind.0, target.local_raw);
    Ok(())
}

pub fn payload_high(bytes: &[u8]) -> Result<u64, StorageError> {
    let (_, target, keys) = LocalPayload::decode(bytes).map_err(|_| StorageError::Corrupt)?;
    let mut high = target.local_raw;
    for key in keys {
        high = high.max(key.local_raw);
    }
    Ok(high)
}

/// A row that has been claimed keeps the target local that forms its reqId.
/// Failed rows are dead letters and do not pin aliases.
pub fn keeps_req_id(lease_gen: u64, attempts: u8, status: u8) -> bool {
    status != 3 && (lease_gen > 0 || attempts > 0 || status == 1)
}

/// A leased row still holds the claim bytes, so disk keys stay put.
pub fn holds_claim_bytes(status: u8) -> bool {
    status == 1
}

/// Failed rows do not pin aliases.
pub fn pins_alias(status: u8) -> bool {
    status != 3
}

fn rewrite_key(
    key: EntityKey,
    kind: u16,
    dropped: u64,
    winner: u64,
    changed: &mut bool,
) -> EntityKey {
    if key.kind.0 == kind && key.local_raw == dropped {
        *changed = true;
        EntityKey {
            kind: EntityKind(kind),
            local_raw: winner,
        }
    } else {
        key
    }
}

fn cols_from_row(row: IdRow) -> RemoteCols {
    RemoteCols {
        shape: row.shape as u8,
        parent_kind: row.parent_kind,
        parent_local: row.parent_local,
        remote_int: row.remote_int,
        remote_text: row.remote_text,
    }
}

fn row_from_cols(kind: u16, local: u64, cols: &RemoteCols) -> Result<IdRow, StorageError> {
    let row = IdRow {
        kind,
        local,
        shape: remote_shape(i64::from(cols.shape))?,
        parent_kind: cols.parent_kind,
        parent_local: cols.parent_local,
        remote_int: cols.remote_int,
        remote_text: cols.remote_text.clone(),
    };
    row.canonical()?;
    Ok(row)
}

fn key_from_cols(kind: u16, cols: &RemoteCols) -> Result<RemoteKey, StorageError> {
    Ok(RemoteKey {
        kind,
        shape: remote_shape(i64::from(cols.shape))?,
        parent_kind: cols.parent_kind,
        parent_local: cols.parent_local,
        remote_int: cols.remote_int,
        remote_text: cols.remote_text.clone(),
    })
}
