use crate::edge::IdEdge;
use crate::persist::{EdgeTx, IdPersist, PersistError, RemoteCols};
use crate::{BindOutcome, CodecCap, EntityKey, EntityKind, LocalId};

pub(crate) fn persist_outcome<T: Copy>(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    kind: EntityKind,
    outcome: BindOutcome<T>,
) -> Result<usize, PersistError> {
    match outcome {
        BindOutcome::Minted(local) | BindOutcome::Existing(local) => {
            persist_bound(edge, tx, kind, local.raw())
        }
        BindOutcome::Collapsed { winner, dropped } => {
            persist_collapse(edge, tx, kind.0, dropped.raw(), winner.raw())
        }
    }
}

pub(crate) fn persist_collapse(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    kind: u16,
    dropped: u64,
    winner: u64,
) -> Result<usize, PersistError> {
    let mut woke = apply_collapse(edge, tx, kind, dropped, winner)?;
    woke += retarget_children(edge, tx, kind, dropped, winner)?;
    tx.evict_alias()?;
    Ok(woke)
}

fn apply_collapse(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    kind: u16,
    dropped: u64,
    winner: u64,
) -> Result<usize, PersistError> {
    let _ = tx.delete_id(kind, dropped)?;
    tx.insert_alias(kind, dropped, winner)?;
    tx.retarget_alias(kind, dropped, winner)?;
    tx.rewrite_outbox_local(kind, dropped, winner)?;
    let mut woke = persist_bound(edge, tx, EntityKind(kind), winner)?;
    woke += tx.wake(EntityKey {
        kind: EntityKind(kind),
        local_raw: dropped,
    })?;
    Ok(woke)
}

pub(crate) fn persist_bound(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    kind: EntityKind,
    local: u64,
) -> Result<usize, PersistError> {
    if !edge.ids.is_issued(&edge.cap, local) {
        return Err(PersistError::Constraint);
    }
    let Some(remote) = edge
        .ids
        .bound_remote(&edge.cap, kind, LocalId::<()>::from_raw(local))
    else {
        return Err(PersistError::Constraint);
    };
    let mut cols = cols_from_borrowed(&edge.cap, remote)?;
    if cols.shape == 3 {
        cols.parent_local = canonical_parent(edge, tx, cols.parent_kind, cols.parent_local)?;
    }
    if let Some(holder) = tx.id_by_remote(kind.0, &cols)?
        && holder != local
    {
        return Err(PersistError::Constraint);
    }
    if tx.id_by_local(kind.0, local)?.as_ref() != Some(&cols) {
        if tx.id_by_local(kind.0, local)?.is_some() {
            let _ = tx.delete_id(kind.0, local)?;
        }
        tx.insert_id(kind.0, local, &cols)?;
    }
    tx.wake(EntityKey {
        kind,
        local_raw: local,
    })
}

pub(crate) fn hydrate_holder<T: Copy>(
    edge: &mut IdEdge,
    tx: &mut dyn IdPersist,
    kind: EntityKind,
    remote: &crate::RemoteId<T>,
) -> Result<(), PersistError> {
    let cols = cols_from_remote(&edge.cap, remote)?;
    let Some(holder) = tx.id_by_remote(kind.0, &cols)? else {
        return Ok(());
    };
    let mut current = holder;
    if let Some(winner) = tx.alias_winner(kind.0, current)? {
        if tx.alias_winner(kind.0, winner)?.is_some() {
            return Err(PersistError::Constraint);
        }
        admit(&mut edge.ids, &edge.cap, current)?;
        admit(&mut edge.ids, &edge.cap, winner)?;
        if !edge.ids.hydrate_alias(&edge.cap, kind, current, winner) {
            return Err(PersistError::Constraint);
        }
        current = winner;
    }
    admit(&mut edge.ids, &edge.cap, current)?;
    if !edge
        .ids
        .hydrate_remote(&edge.cap, kind, LocalId::from_raw(current), remote.clone())
    {
        return Err(PersistError::Constraint);
    }
    Ok(())
}

pub(crate) fn persist_remote<T: Copy>(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    kind: EntityKind,
    local: u64,
    remote: &crate::RemoteId<T>,
) -> Result<usize, PersistError> {
    if !edge.ids.is_issued(&edge.cap, local) {
        return Err(PersistError::Constraint);
    }
    let cols = cols_from_remote(&edge.cap, remote)?;
    if let Some(holder) = tx.id_by_remote(kind.0, &cols)?
        && holder != local
    {
        return Err(PersistError::Constraint);
    }
    if tx.id_by_local(kind.0, local)?.as_ref() != Some(&cols) {
        if tx.id_by_local(kind.0, local)?.is_some() {
            let _ = tx.delete_id(kind.0, local)?;
        }
        tx.insert_id(kind.0, local, &cols)?;
    }
    tx.wake(EntityKey {
        kind,
        local_raw: local,
    })
}

pub(crate) fn hydrate_local(
    edge: &mut IdEdge,
    tx: &mut dyn IdPersist,
    kind: EntityKind,
    local: u64,
) -> Result<bool, PersistError> {
    let mut current = local;
    if let Some(winner) = tx.alias_winner(kind.0, current)? {
        if tx.alias_winner(kind.0, winner)?.is_some() {
            return Err(PersistError::Constraint);
        }
        admit(&mut edge.ids, &edge.cap, current)?;
        admit(&mut edge.ids, &edge.cap, winner)?;
        if !edge.ids.hydrate_alias(&edge.cap, kind, current, winner) {
            return Err(PersistError::Constraint);
        }
        current = winner;
    }
    let Some(mut cols) = tx.id_by_local(kind.0, current)? else {
        return Ok(false);
    };
    admit(&mut edge.ids, &edge.cap, current)?;
    if cols.shape == 3 {
        cols.parent_local = canonical_parent(edge, tx, cols.parent_kind, cols.parent_local)?;
    }
    let remote = remote_from_cols::<()>(&edge.cap, &cols)?;
    if !edge
        .ids
        .hydrate_remote(&edge.cap, kind, LocalId::from_raw(current), remote)
    {
        return Err(PersistError::Constraint);
    }
    Ok(true)
}

pub(crate) fn canonical_remote<T: Copy>(
    edge: &mut IdEdge,
    tx: &mut dyn IdPersist,
    remote: crate::RemoteId<T>,
) -> Result<crate::RemoteId<T>, PersistError> {
    let Some((parent_kind, parent_local, id)) = edge.cap.scoped(&remote) else {
        return Ok(remote);
    };
    let parent = canonical_parent(edge, tx, parent_kind.0, parent_local)?;
    Ok(edge.cap.remote_scoped(parent_kind, parent, id))
}

pub(crate) fn canonical_parent(
    edge: &mut IdEdge,
    tx: &mut dyn IdPersist,
    parent_kind: u16,
    parent_local: u64,
) -> Result<u64, PersistError> {
    if let Some(winner) = tx.alias_winner(parent_kind, parent_local)? {
        if tx.alias_winner(parent_kind, winner)?.is_some() {
            return Err(PersistError::Constraint);
        }
        admit(&mut edge.ids, &edge.cap, parent_local)?;
        admit(&mut edge.ids, &edge.cap, winner)?;
        if !edge
            .ids
            .hydrate_alias(&edge.cap, EntityKind(parent_kind), parent_local, winner)
        {
            return Err(PersistError::Constraint);
        }
        return Ok(winner);
    }
    Ok(edge
        .ids
        .canonical(
            EntityKind(parent_kind),
            LocalId::<()>::from_raw(parent_local),
        )
        .raw())
}

fn retarget_children(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    parent_kind: u16,
    dropped: u64,
    winner: u64,
) -> Result<usize, PersistError> {
    let mut queue = alloc::vec::Vec::new();
    queue.push((parent_kind, dropped, winner));
    let mut woke = 0usize;
    while let Some((parent_kind, dropped, winner)) = queue.pop() {
        let children = tx.scoped_children(parent_kind, dropped)?;
        for (kind, local, id) in children {
            let next = RemoteCols {
                shape: 3,
                parent_kind,
                parent_local: winner,
                remote_int: id,
                remote_text: alloc::string::String::new(),
            };
            if let Some(holder) = tx.id_by_remote(kind, &next)?
                && holder != local
            {
                edge.ids.forget_pair(kind, local);
                hydrate_local(edge, tx, EntityKind(kind), holder)?;
                woke += apply_collapse(edge, tx, kind, local, holder)?;
                admit(&mut edge.ids, &edge.cap, local)?;
                admit(&mut edge.ids, &edge.cap, holder)?;
                if !edge
                    .ids
                    .hydrate_alias(&edge.cap, EntityKind(kind), local, holder)
                {
                    return Err(PersistError::Constraint);
                }
                queue.push((kind, local, holder));
                continue;
            }
            let _ = tx.delete_id(kind, local)?;
            tx.insert_id(kind, local, &next)?;
        }
        edge.ids.retarget_scoped(parent_kind, dropped, winner);
    }
    Ok(woke)
}

fn admit(ids: &mut crate::IdMap, cap: &CodecCap, local: u64) -> Result<(), PersistError> {
    if ids.admit_issued(cap, local) {
        Ok(())
    } else {
        Err(PersistError::Constraint)
    }
}

pub(crate) fn cols_from_remote<T>(
    cap: &CodecCap,
    remote: &crate::RemoteId<T>,
) -> Result<RemoteCols, PersistError> {
    cols_from_parts(cap.i64(remote), cap.text(remote), cap.scoped(remote))
}

fn cols_from_borrowed<T>(
    cap: &CodecCap,
    remote: crate::BorrowedRemote<'_, T>,
) -> Result<RemoteCols, PersistError> {
    cols_from_parts(cap.i64(&remote), cap.text(&remote), cap.scoped(&remote))
}

fn cols_from_parts(
    int: Option<i64>,
    text: Option<&str>,
    scoped: Option<(EntityKind, u64, i64)>,
) -> Result<RemoteCols, PersistError> {
    if let Some(id) = int {
        return Ok(RemoteCols {
            shape: 1,
            parent_kind: 0,
            parent_local: 0,
            remote_int: id,
            remote_text: alloc::string::String::new(),
        });
    }
    if let Some(text) = text {
        return Ok(RemoteCols {
            shape: 2,
            parent_kind: 0,
            parent_local: 0,
            remote_int: 0,
            remote_text: text.into(),
        });
    }
    if let Some((parent_kind, parent_local, id)) = scoped {
        return Ok(RemoteCols {
            shape: 3,
            parent_kind: parent_kind.0,
            parent_local,
            remote_int: id,
            remote_text: alloc::string::String::new(),
        });
    }
    Err(PersistError::Corrupt)
}

pub(crate) fn remote_from_cols<T>(
    cap: &CodecCap,
    cols: &RemoteCols,
) -> Result<crate::RemoteId<T>, PersistError> {
    match cols.shape {
        1 => Ok(cap.remote_i64(cols.remote_int)),
        2 => cap
            .remote_text(cols.remote_text.as_str())
            .map_err(|_| PersistError::Corrupt),
        3 => Ok(cap.remote_scoped(
            EntityKind(cols.parent_kind),
            cols.parent_local,
            cols.remote_int,
        )),
        _ => Err(PersistError::Corrupt),
    }
}
