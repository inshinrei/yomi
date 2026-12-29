use crate::edge::IdEdge;
use crate::persist::{EdgeTx, PersistError, RemoteCols};
use crate::{EntityKey, EntityKind};

pub(crate) fn persist_live(edge: &mut IdEdge, tx: &mut dyn EdgeTx) -> Result<(), PersistError> {
    let mut pairs = alloc::vec::Vec::new();
    edge.ids.each_bound(|kind, local, remote| {
        pairs.push((kind, local, remote.clone()));
    });
    for (kind, local, remote) in pairs {
        let cols = cols_from_raw(&remote)?;
        if tx.id_by_local(kind, local)?.as_ref() != Some(&cols) {
            if tx.id_by_local(kind, local)?.is_some() {
                let _ = tx.delete_id(kind, local)?;
            }
            tx.insert_id(kind, local, &cols)?;
        }
        tx.note_local(local)?;
        if cols.shape == 3 {
            tx.note_local(cols.parent_local)?;
        }
        tx.wake(EntityKey {
            kind: EntityKind(kind),
            local_raw: local,
        })?;
    }
    let mut aliases = alloc::vec::Vec::new();
    edge.ids.each_alias(|kind, dropped, winner| {
        aliases.push((kind, dropped, winner));
    });
    for (kind, dropped, winner) in aliases {
        if tx.alias_winner(kind, dropped)? != Some(winner) {
            let _ = tx.delete_id(kind, dropped)?;
            tx.insert_alias(kind, dropped, winner)?;
            tx.retarget_alias(kind, dropped, winner)?;
            tx.rewrite_outbox_local(kind, dropped, winner)?;
            tx.wake(EntityKey {
                kind: EntityKind(kind),
                local_raw: dropped,
            })?;
        }
    }
    Ok(())
}

fn cols_from_raw(remote: &crate::remote::RemoteRaw) -> Result<RemoteCols, PersistError> {
    match remote {
        crate::remote::RemoteRaw::Int64(id) => Ok(RemoteCols {
            shape: 1,
            parent_kind: 0,
            parent_local: 0,
            remote_int: *id,
            remote_text: alloc::string::String::new(),
        }),
        crate::remote::RemoteRaw::Text(text) => Ok(RemoteCols {
            shape: 2,
            parent_kind: 0,
            parent_local: 0,
            remote_int: 0,
            remote_text: text.as_str().into(),
        }),
        crate::remote::RemoteRaw::ScopedInt64 {
            parent_kind,
            parent_local,
            id,
        } => Ok(RemoteCols {
            shape: 3,
            parent_kind: *parent_kind,
            parent_local: *parent_local,
            remote_int: *id,
            remote_text: alloc::string::String::new(),
        }),
    }
}
