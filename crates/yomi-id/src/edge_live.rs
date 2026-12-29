use crate::edge::IdEdge;
use crate::persist::{EdgeTx, PersistError};
use crate::remote::RemoteRaw;
use crate::{EntityKind, LocalId};

pub(crate) fn persist_delta(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    before_pairs: &[(u16, u64, RemoteRaw)],
    before_alias: &[(u16, u64, u64)],
) -> Result<(), PersistError> {
    let mut aliases = alloc::vec::Vec::new();
    edge.ids.each_alias(|kind, dropped, winner| {
        aliases.push((kind, dropped, winner));
    });
    for (kind, dropped, winner) in aliases {
        if before_alias.contains(&(kind, dropped, winner))
            && tx.alias_winner(kind, dropped)? == Some(winner)
        {
            continue;
        }
        let woke = crate::edge_bind::persist_collapse(edge, tx, kind, dropped, winner)?;
        edge.woke = edge.woke.saturating_add(woke);
    }
    let mut pairs = alloc::vec::Vec::new();
    edge.ids.each_bound(|kind, local, remote| {
        pairs.push((kind, local, remote.clone()));
    });
    for (kind, local, remote) in pairs {
        if before_pairs
            .iter()
            .any(|seen| seen.0 == kind && seen.1 == local && seen.2 == remote)
        {
            continue;
        }
        resolve_disk_miss(edge, tx, kind, local, &remote)?;
    }
    Ok(())
}

fn resolve_disk_miss(
    edge: &mut IdEdge,
    tx: &mut dyn EdgeTx,
    kind: u16,
    local: u64,
    remote: &RemoteRaw,
) -> Result<(), PersistError> {
    let cols = cols_from_raw(remote)?;
    if let Some(holder) = tx.id_by_remote(kind, &cols)?
        && holder != local
    {
        let remote_id = crate::edge_bind::remote_from_cols::<()>(&edge.cap, &cols)?;
        edge.ids.drop_pair(kind, local);
        edge.hydrate_local(tx, EntityKind(kind), holder)?;
        let outcome = edge.ids.bind_or_collapse(
            &edge.cap,
            EntityKind(kind),
            LocalId::<()>::from_raw(local),
            remote_id,
            |_, holder| holder,
        );
        let woke = edge.persist_outcome(tx, EntityKind(kind), outcome)?;
        edge.woke = edge.woke.saturating_add(woke);
        return Ok(());
    }
    if !edge.ids.is_issued(&edge.cap, local) {
        return Err(PersistError::Constraint);
    }
    match edge
        .ids
        .bound_remote(&edge.cap, EntityKind(kind), LocalId::<()>::from_raw(local))
    {
        Some(_) => {
            let woke = edge.persist_bound(tx, EntityKind(kind), local)?;
            edge.woke = edge.woke.saturating_add(woke);
            Ok(())
        }
        None => Ok(()),
    }
}

fn cols_from_raw(remote: &RemoteRaw) -> Result<crate::RemoteCols, PersistError> {
    match remote {
        RemoteRaw::Int64(id) => Ok(crate::RemoteCols {
            shape: 1,
            parent_kind: 0,
            parent_local: 0,
            remote_int: *id,
            remote_text: alloc::string::String::new(),
        }),
        RemoteRaw::Text(text) => Ok(crate::RemoteCols {
            shape: 2,
            parent_kind: 0,
            parent_local: 0,
            remote_int: 0,
            remote_text: text.as_str().into(),
        }),
        RemoteRaw::ScopedInt64 {
            parent_kind,
            parent_local,
            id,
        } => Ok(crate::RemoteCols {
            shape: 3,
            parent_kind: *parent_kind,
            parent_local: *parent_local,
            remote_int: *id,
            remote_text: alloc::string::String::new(),
        }),
    }
}
