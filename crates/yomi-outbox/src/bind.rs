use yomi_id::{BindOutcome, CodecCap, EntityKey, EntityKind, IdMap, LocalId, RemoteId};
use yomi_storage::{StorageError, StoragePort, StorageTx};

use crate::OutboxWorker;
use crate::wire::{key_from_remote, remote_from_row};

const ALIAS_RETENTION: u64 = 1_024;

/// One bind request. `prefer_visible` chooses the surviving local on collapse.
pub struct BindAsk<T, F> {
    pub kind: EntityKind,
    pub optimistic: LocalId<T>,
    pub remote: RemoteId<T>,
    pub prefer_visible: F,
    pub now_ms: u64,
}

/// Bind, persist, and wake. `IdMap` is updated only after the write commits.
pub fn bind_and_persist<T, S, F>(
    store: &mut S,
    worker: &mut OutboxWorker,
    ctx: &mut crate::IdCtx<'_>,
    ask: BindAsk<T, F>,
) -> Result<BindOutcome<T>, StorageError>
where
    T: Copy,
    S: StoragePort,
    F: Fn(LocalId<T>, LocalId<T>) -> LocalId<T>,
{
    let cap = ctx.cap;
    let ids = &mut *ctx.ids;
    let high = store.read_tx(|rx| rx.id_high_water())?;
    ids.restore_high_water(cap, high);
    let mut stage = IdMap::new();
    stage.restore_high_water(cap, high.max(ids.next_local().saturating_sub(1)));
    store.read_tx(|rx| {
        hydrate_bind_inputs(&mut stage, cap, rx, ask.kind, ask.optimistic, &ask.remote)
    })?;
    copy_live_pair(&mut stage, cap, ids, ask.kind, ask.optimistic)?;
    let outcome = stage.bind_or_collapse(
        cap,
        ask.kind,
        ask.optimistic,
        ask.remote.clone(),
        ask.prefer_visible,
    );
    store.write_tx(|tx| persist_outcome(worker, tx, cap, &stage, ask.kind, outcome, ask.now_ms))?;
    apply_outcome(ids, cap, ask.kind, outcome, &ask.remote)?;
    Ok(outcome)
}

/// Inbound `resolve_or_mint` with the same commit-then-apply ordering.
pub fn resolve_and_persist<T: Copy, S: StoragePort>(
    store: &mut S,
    worker: &mut OutboxWorker,
    ctx: &mut crate::IdCtx<'_>,
    kind: EntityKind,
    remote: RemoteId<T>,
    now_ms: u64,
) -> Result<BindOutcome<T>, StorageError> {
    let cap = ctx.cap;
    let ids = &mut *ctx.ids;
    let high = store.read_tx(|rx| rx.id_high_water())?;
    ids.restore_high_water(cap, high);
    let mut stage = IdMap::new();
    stage.restore_high_water(cap, high.max(ids.next_local().saturating_sub(1)));
    store.read_tx(|rx| hydrate_remote_holder(&mut stage, cap, rx, kind, &remote))?;
    let outcome = stage.resolve_or_mint(cap, kind, remote.clone());
    store.write_tx(|tx| persist_outcome(worker, tx, cap, &stage, kind, outcome, now_ms))?;
    apply_outcome(ids, cap, kind, outcome, &remote)?;
    Ok(outcome)
}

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
            persist_bound::<T>(worker, tx, cap, ids, kind, local.raw(), now_ms)
        }
        BindOutcome::Collapsed { winner, dropped } => {
            let _ = tx.delete_id(kind.0, dropped.raw())?;
            tx.insert_alias(kind.0, dropped.raw(), winner.raw())?;
            tx.retarget_alias(kind.0, dropped.raw(), winner.raw())?;
            let woke_winner = persist_bound::<T>(worker, tx, cap, ids, kind, winner.raw(), now_ms)?;
            let woke_dropped = worker.on_remote_bound(
                tx,
                EntityKey {
                    kind,
                    local_raw: dropped.raw(),
                },
                now_ms,
            )?;
            prune_aliases(tx)?;
            woke_winner
                .checked_add(woke_dropped)
                .ok_or(StorageError::Corrupt)
        }
    }
}

fn persist_bound<T>(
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
    let Some(remote) = ids.bound_remote(cap, kind, LocalId::<T>::from_raw(local)) else {
        return Ok(0);
    };
    let row = crate::wire::row_from_borrowed(cap, kind.0, local, remote)?;
    if let Some(holder) = tx.id_by_remote(&crate::wire::key_from_row(&row))?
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

fn hydrate_bind_inputs<T>(
    stage: &mut IdMap,
    cap: &CodecCap,
    rx: &dyn yomi_storage::StoreRead,
    kind: EntityKind,
    optimistic: LocalId<T>,
    remote: &RemoteId<T>,
) -> Result<(), StorageError> {
    hydrate_local_read(stage, cap, rx, kind, optimistic.raw())?;
    hydrate_remote_holder(stage, cap, rx, kind, remote)
}

fn hydrate_remote_holder<T>(
    stage: &mut IdMap,
    cap: &CodecCap,
    rx: &dyn yomi_storage::StoreRead,
    kind: EntityKind,
    remote: &RemoteId<T>,
) -> Result<(), StorageError> {
    let key = key_from_remote(cap, kind.0, remote)?;
    if let Some(holder) = rx.id_by_remote(&key)? {
        hydrate_local_read(stage, cap, rx, kind, holder)?;
    }
    Ok(())
}

pub(crate) fn hydrate_local_read(
    ids: &mut IdMap,
    cap: &CodecCap,
    rx: &dyn yomi_storage::IdRead,
    kind: EntityKind,
    local: u64,
) -> Result<(), StorageError> {
    hydrate_local_with(
        ids,
        cap,
        kind,
        local,
        |kind, dropped| rx.alias_winner(kind, dropped),
        |kind, local| rx.id_by_local(kind, local),
    )
}

pub(crate) fn hydrate_local_tx(
    ids: &mut IdMap,
    cap: &CodecCap,
    tx: &mut dyn StorageTx,
    kind: EntityKind,
    local: u64,
) -> Result<(), StorageError> {
    let mut current = local;
    let mut hops = 0u8;
    while hops < 32 {
        let Some(winner) = tx.alias_winner(kind.0, current)? else {
            break;
        };
        admit_persisted(ids, cap, current)?;
        admit_persisted(ids, cap, winner)?;
        if !ids.hydrate_alias(cap, kind, current, winner) {
            return Err(StorageError::Constraint);
        }
        current = winner;
        hops = hops.saturating_add(1);
    }
    if let Some(row) = tx.id_by_local(kind.0, current)? {
        admit_persisted(ids, cap, current)?;
        let remote = remote_from_row::<()>(cap, &row)?;
        if !ids.hydrate_remote(cap, kind, LocalId::from_raw(current), remote) {
            return Err(StorageError::Constraint);
        }
    }
    Ok(())
}

fn admit_persisted(ids: &mut IdMap, cap: &CodecCap, local: u64) -> Result<(), StorageError> {
    if ids.admit_issued(cap, local) {
        Ok(())
    } else {
        Err(StorageError::Constraint)
    }
}

fn hydrate_local_with(
    ids: &mut IdMap,
    cap: &CodecCap,
    kind: EntityKind,
    mut local: u64,
    mut alias: impl FnMut(u16, u64) -> Result<Option<u64>, StorageError>,
    mut by_local: impl FnMut(u16, u64) -> Result<Option<yomi_storage::IdRow>, StorageError>,
) -> Result<(), StorageError> {
    let mut hops = 0u8;
    while hops < 32 {
        let Some(winner) = alias(kind.0, local)? else {
            break;
        };
        admit_persisted(ids, cap, local)?;
        admit_persisted(ids, cap, winner)?;
        if !ids.hydrate_alias(cap, kind, local, winner) {
            return Err(StorageError::Constraint);
        }
        local = winner;
        hops = hops.saturating_add(1);
    }
    if let Some(row) = by_local(kind.0, local)? {
        admit_persisted(ids, cap, local)?;
        let remote = remote_from_row::<()>(cap, &row)?;
        if !ids.hydrate_remote(cap, kind, LocalId::from_raw(local), remote) {
            return Err(StorageError::Constraint);
        }
    }
    Ok(())
}

fn copy_live_pair<T>(
    stage: &mut IdMap,
    cap: &CodecCap,
    ids: &IdMap,
    kind: EntityKind,
    optimistic: LocalId<T>,
) -> Result<(), StorageError> {
    if ids.is_issued(cap, optimistic.raw()) {
        admit_persisted(stage, cap, optimistic.raw())?;
    }
    if let Some(remote) = ids.bound_remote(cap, kind, optimistic) {
        let owned = remote_from_borrowed(cap, remote)?;
        let _ = stage.hydrate_remote(cap, kind, optimistic, owned);
    }
    Ok(())
}

fn remote_from_borrowed<T>(
    cap: &CodecCap,
    remote: yomi_id::BorrowedRemote<'_, T>,
) -> Result<RemoteId<T>, StorageError> {
    if let Some(id) = cap.i64(&remote) {
        return Ok(cap.remote_i64(id));
    }
    if let Some(text) = cap.text(&remote) {
        return cap.remote_text(text).map_err(|_| StorageError::Corrupt);
    }
    if let Some((parent_kind, parent_local, id)) = cap.scoped(&remote) {
        return Ok(cap.remote_scoped(parent_kind, parent_local, id));
    }
    Err(StorageError::Corrupt)
}

fn apply_outcome<T>(
    ids: &mut IdMap,
    cap: &CodecCap,
    kind: EntityKind,
    outcome: BindOutcome<T>,
    remote: &RemoteId<T>,
) -> Result<(), StorageError> {
    match outcome {
        BindOutcome::Existing(local) | BindOutcome::Minted(local) => {
            admit_persisted(ids, cap, local.raw())?;
            if !ids.hydrate_remote(cap, kind, local, remote.clone()) {
                ids.forget_local(kind, local.raw());
                if !ids.hydrate_remote(cap, kind, local, remote.clone()) {
                    return Err(StorageError::Constraint);
                }
            }
            Ok(())
        }
        BindOutcome::Collapsed { winner, dropped } => {
            admit_persisted(ids, cap, winner.raw())?;
            admit_persisted(ids, cap, dropped.raw())?;
            ids.forget_local(kind, dropped.raw());
            if !ids.hydrate_alias(cap, kind, dropped.raw(), winner.raw()) {
                return Err(StorageError::Constraint);
            }
            if ids.bound_remote(cap, kind, winner).is_none()
                && !ids.hydrate_remote(cap, kind, winner, remote.clone())
            {
                return Err(StorageError::Constraint);
            }
            Ok(())
        }
    }
}

fn prune_aliases(tx: &mut dyn StorageTx) -> Result<(), StorageError> {
    while tx.alias_count()? > ALIAS_RETENTION {
        let Some((kind, dropped)) = tx.oldest_alias()? else {
            break;
        };
        if !tx.prune_alias(kind, dropped)? {
            break;
        }
    }
    Ok(())
}
