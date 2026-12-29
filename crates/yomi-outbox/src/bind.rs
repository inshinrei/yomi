use yomi_id::{BindOutcome, CodecCap, EntityKey, EntityKind, IdMap};
use yomi_storage::{IdRow, RemoteKey, RemoteShape, StorageError, StorageTx, remote_shape};

use crate::OutboxWorker;

/// Persist a completed [`IdMap::bind_or_collapse`] and wake waiters.
///
/// An unissued local that `bind_or_collapse` left unbound is not persisted
/// and wakes nobody. A remote already held by a different local is a
/// constraint: collapse must go through `BindOutcome::Collapsed`.
pub fn persist_outcome<T>(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    cap: &CodecCap,
    ids: &IdMap,
    kind: EntityKind,
    outcome: BindOutcome<T>,
    now_ms: u64,
) -> Result<usize, StorageError> {
    match outcome {
        BindOutcome::Existing(local) | BindOutcome::Minted(local) => {
            persist_bound(worker, tx, cap, ids, kind, local.raw(), now_ms)
        }
        BindOutcome::Collapsed { winner, dropped } => {
            let _ = tx.delete_id(kind.0, dropped.raw())?;
            tx.insert_alias(kind.0, dropped.raw(), winner.raw())?;
            tx.retarget_alias(kind.0, dropped.raw(), winner.raw())?;
            let woke_winner = persist_bound(worker, tx, cap, ids, kind, winner.raw(), now_ms)?;
            let woke_dropped = worker.on_remote_bound(
                tx,
                EntityKey {
                    kind,
                    local_raw: dropped.raw(),
                },
                now_ms,
            )?;
            woke_winner
                .checked_add(woke_dropped)
                .ok_or(StorageError::Corrupt)
        }
    }
}

fn persist_bound(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    cap: &CodecCap,
    ids: &IdMap,
    kind: EntityKind,
    local: u64,
    now_ms: u64,
) -> Result<usize, StorageError> {
    if !ids.is_issued(cap, local) {
        return Ok(0);
    }
    let Some(parts) = ids.remote_parts(cap, kind, local) else {
        return Ok(0);
    };
    let row = row_from_parts(kind.0, local, &parts)?;
    if let Some(holder) = tx.id_by_remote(&remote_key(&row))?
        && holder != local
    {
        return Err(StorageError::Constraint);
    }
    if tx.id_by_local(kind.0, local)?.is_some() {
        let _ = tx.delete_id(kind.0, local)?;
    }
    tx.insert_id(&row)?;
    worker.on_remote_bound(
        tx,
        EntityKey {
            kind,
            local_raw: local,
        },
        now_ms,
    )
}

pub fn row_from_parts(
    kind: u16,
    local: u64,
    parts: &yomi_id::RemoteParts,
) -> Result<IdRow, StorageError> {
    let row = IdRow {
        kind,
        local,
        shape: remote_shape(i64::from(parts.shape))?,
        parent_kind: parts.parent_kind,
        parent_local: parts.parent_local,
        remote_int: parts.remote_int,
        remote_text: parts.remote_text.as_str().into(),
    };
    row.canonical()?;
    Ok(row)
}

pub fn parts_from_row(row: &IdRow) -> yomi_id::RemoteParts {
    yomi_id::RemoteParts {
        shape: row.shape as u8,
        parent_kind: row.parent_kind,
        parent_local: row.parent_local,
        remote_int: row.remote_int,
        remote_text: row.remote_text.as_str().into(),
    }
}

fn remote_key(row: &IdRow) -> RemoteKey {
    RemoteKey {
        kind: row.kind,
        shape: row.shape,
        parent_kind: row.parent_kind,
        parent_local: row.parent_local,
        remote_int: row.remote_int,
        remote_text: row.remote_text.clone(),
    }
}

const _: () = {
    let _ = RemoteShape::Int64;
};
