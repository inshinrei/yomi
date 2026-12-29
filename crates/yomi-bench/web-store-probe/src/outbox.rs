use yomi_storage::StoragePort;

use crate::codec::ProbeCodec;
use crate::{open_profile, prepare};

pub(crate) async fn outbox_line() -> Result<(), String> {
    let mut store = open_profile("outbox")
        .await
        .map_err(|err| format!("fail open outbox {err:?}"))?;
    prepare(&mut store).map_err(|err| format!("fail migrate outbox {err:?}"))?;
    let target = yomi_id::EntityKey {
        kind: yomi_id::EntityKind(1),
        local_raw: 9,
    };
    let dep = yomi_id::EntityKey {
        kind: yomi_id::EntityKind(1),
        local_raw: 8,
    };
    let payload = yomi_id::LocalPayload::encode(1, target, &[dep])
        .map_err(|_| "fail outbox payload".to_string())?;
    let seq = store
        .write_tx(|tx| {
            tx.put_entity(1, 9, b"optimistic")?;
            yomi_outbox::OutboxWorker::enqueue_in_tx(tx, target, 1, &payload, 11)
        })
        .map_err(|err| format!("fail outbox write {err:?}"))?;
    let entity = store
        .read_tx(|rx| rx.entity_bytes(1, 9))
        .map_err(|err| format!("fail outbox read {err:?}"))?;
    let row = store
        .read_tx(|rx| rx.outbox_row(seq))
        .map_err(|err| format!("fail outbox row {err:?}"))?;
    if entity.as_deref() != Some(&b"optimistic"[..]) {
        return Err("fail outbox entity".to_string());
    }
    match row {
        Some(found) if found.payload == payload.as_bytes() => {}
        _ => return Err("fail outbox row missing".to_string()),
    }
    let mut worker = yomi_outbox::OutboxWorker::with_defaults();
    let mut edge =
        yomi_outbox::open_edge(&store).map_err(|err| format!("fail open edge {err:?}"))?;
    store
        .write_tx(|tx| {
            let claimed = worker
                .claim_next(tx, 11, true)?
                .ok_or(yomi_storage::StorageError::Constraint)?;
            worker.park_waiting_remote(tx, seq, claimed.2, dep)?;
            Ok(())
        })
        .map_err(|err| format!("fail outbox wait {err:?}"))?;
    let parked = store
        .read_tx(|rx| rx.outbox_state(seq))
        .map_err(|err| format!("fail outbox parked {err:?}"))?
        .ok_or_else(|| "fail outbox parked missing".to_string())?;
    if parked.status != 2 || parked.waiting_local != Some(8) || parked.attempts != 0 {
        return Err("fail outbox not waiting".to_string());
    }
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 12, |body| {
        body.bind_ack::<ProbeCodec>(
            dep.kind,
            yomi_id::LocalId::<()>::from_raw(8),
            &80i64.to_le_bytes(),
            |id, _| id,
        )?;
        Ok(())
    })
    .map_err(|err| format!("fail outbox bind {err:?}"))?;
    let woken = store
        .read_tx(|rx| rx.outbox_state(seq))
        .map_err(|err| format!("fail outbox woken {err:?}"))?
        .ok_or_else(|| "fail outbox woken missing".to_string())?;
    if woken.status != 0 || !woken.claimable || woken.attempts != 0 {
        return Err("fail outbox wake".to_string());
    }
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 13, |body| {
        body.bind_ack::<ProbeCodec>(
            target.kind,
            yomi_id::LocalId::<()>::from_raw(9),
            &90i64.to_le_bytes(),
            |id, _| id,
        )?;
        Ok(())
    })
    .map_err(|err| format!("fail outbox bind target {err:?}"))?;
    let skipped = yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 14, |body| {
        let claimed = body
            .with_worker(|worker, tx| worker.claim_next(tx, 14, true))
            .map_err(yomi_storage::map_err)?
            .ok_or(yomi_id::PersistError::Constraint)?;
        body.encode_claimed::<ProbeCodec>(seq, claimed.2, &())
    })
    .map_err(|err| format!("fail outbox ack skip {err:?}"))?;
    if skipped != yomi_id::EncodeLease::Acked {
        return Err("fail outbox duplicate post".to_string());
    }
    if store
        .read_tx(|rx| rx.outbox_row(seq))
        .map_err(|err| format!("fail outbox gone {err:?}"))?
        .is_some()
    {
        return Err("fail outbox row remains".to_string());
    }
    let _ = store.quiesce(5_000);
    Ok(())
}
