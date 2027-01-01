use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

use crate::codec::ProbeCodec;
use crate::open_profile;

pub(crate) async fn outbox_line() -> Result<(), String> {
    let mut store = open_profile("outbox")
        .await
        .map_err(|err| format!("fail open outbox {err:?}"))?;
    store
        .run_migrations(8, &ID_MIGRATIONS[..8])
        .map_err(|err| format!("fail migrate outbox v8 {err:?}"))?;
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .map_err(|err| format!("fail migrate outbox {err:?}"))?;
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
            tx.put_entity(
                1,
                9,
                b"optimistic",
                yomi_storage::EntityParentWrite::Set { kind: 1, local: 8 },
                yomi_storage::EntityRankWrite::Keep,
            )?;
            yomi_outbox::OutboxWorker::enqueue_in_tx(tx, target, 1, &payload, 11)
        })
        .map_err(|err| format!("fail outbox write {err:?}"))?;
    let entity = store
        .read_tx(|rx| rx.entity_bytes(1, 9))
        .map_err(|err| format!("fail outbox read {err:?}"))?;
    let parent = store
        .read_tx(|rx| rx.entity_parent(1, 9))
        .map_err(|err| format!("fail outbox parent {err:?}"))?;
    if parent != Some((1, 8)) {
        return Err("fail outbox parent".to_string());
    }
    store
        .write_tx(|tx| {
            tx.put_entity(
                1,
                9,
                b"kept",
                yomi_storage::EntityParentWrite::Keep,
                yomi_storage::EntityRankWrite::Keep,
            )
        })
        .map_err(|err| format!("fail keep parent {err:?}"))?;
    let kept = store
        .read_tx(|rx| rx.entity_parent(1, 9))
        .map_err(|err| format!("fail keep read {err:?}"))?;
    if kept != Some((1, 8)) {
        return Err("fail keep parent".to_string());
    }
    store
        .write_tx(|tx| {
            tx.put_entity(
                1,
                9,
                b"moved",
                yomi_storage::EntityParentWrite::Set { kind: 1, local: 7 },
                yomi_storage::EntityRankWrite::Keep,
            )
        })
        .map_err(|err| format!("fail set parent {err:?}"))?;
    let moved = store
        .read_tx(|rx| rx.entity_parent(1, 9))
        .map_err(|err| format!("fail set read {err:?}"))?;
    if moved != Some((1, 7)) {
        return Err("fail set parent".to_string());
    }
    store
        .write_tx(|tx| {
            tx.put_entity(
                1,
                9,
                b"cleared",
                yomi_storage::EntityParentWrite::Clear,
                yomi_storage::EntityRankWrite::Keep,
            )
        })
        .map_err(|err| format!("fail clear parent {err:?}"))?;
    let cleared = store
        .read_tx(|rx| rx.entity_parent(1, 9))
        .map_err(|err| format!("fail clear read {err:?}"))?;
    if cleared.is_some() {
        return Err("fail clear parent".to_string());
    }
    web_parent_lists(&mut store)?;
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
    let dropped = yomi_id::EntityKey {
        kind: yomi_id::EntityKind(1),
        local_raw: 4,
    };
    let marker_seq = store
        .write_tx(|tx| {
            yomi_outbox::OutboxWorker::enqueue_in_tx(
                tx,
                dropped,
                1,
                &yomi_id::LocalPayload::encode(1, dropped, &[])
                    .map_err(|_| yomi_storage::StorageError::Constraint)?,
                15,
            )
        })
        .map_err(|err| format!("fail outbox marker row {err:?}"))?;
    let claimed = store
        .write_tx(|tx| worker.claim_next(tx, 15, true))
        .map_err(|err| format!("fail outbox marker claim {err:?}"))?
        .ok_or_else(|| "fail outbox marker claim missing".to_string())?;
    if claimed.0.seq_id() != marker_seq {
        return Err("fail outbox marker seq".to_string());
    }
    let marked = store
        .write_tx(|tx| worker.complete_ack(tx, marker_seq, claimed.2, Some("web")))
        .map_err(|err| format!("fail outbox marker write {err:?}"))?;
    if marked != yomi_outbox::LeaseOutcome::Applied {
        return Err("fail outbox marker outcome".to_string());
    }
    let before = store
        .read_tx(|rx| rx.ack_marker(1, 4))
        .map_err(|err| format!("fail outbox marker before {err:?}"))?;
    if before.as_deref() != Some("web") {
        return Err("fail outbox marker missing".to_string());
    }
    yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 16, |body| {
        body.bind_ack::<ProbeCodec>(
            dropped.kind,
            yomi_id::LocalId::<()>::from_raw(9),
            &90i64.to_le_bytes(),
            |id, _| id,
        )?;
        body.bind_ack::<ProbeCodec>(
            dropped.kind,
            yomi_id::LocalId::<()>::from_raw(4),
            &90i64.to_le_bytes(),
            |_, holder| holder,
        )?;
        Ok(())
    })
    .map_err(|err| format!("fail outbox marker collapse {err:?}"))?;
    let moved = store
        .read_tx(|rx| rx.ack_marker(1, 9))
        .map_err(|err| format!("fail outbox marker read {err:?}"))?;
    if moved.is_some() {
        return Err("fail outbox marker winner".to_string());
    }
    let gone = store
        .read_tx(|rx| rx.ack_marker(1, 4))
        .map_err(|err| format!("fail outbox marker dropped {err:?}"))?;
    if gone.is_some() {
        return Err("fail outbox marker stayed".to_string());
    }
    let _ = store.quiesce(5_000);
    Ok(())
}

fn web_rank_order(store: &mut yomi_web::WebStore) -> Result<(), String> {
    let ranks = [0_u64, 1, (1 << 63) - 1, 1 << 63, u64::MAX];
    store
        .write_tx(|tx| {
            for (index, rank) in ranks.iter().enumerate() {
                tx.put_entity(
                    2,
                    index as u64 + 1,
                    b"r",
                    yomi_storage::EntityParentWrite::Keep,
                    yomi_storage::EntityRankWrite::Set(*rank),
                )?;
            }
            Ok(())
        })
        .map_err(|err| format!("fail web rank write {err:?}"))?;
    let rows = store
        .read_tx(|rx| rx.list_entities(2, None, 8))
        .map_err(|err| format!("fail web rank scan {err:?}"))?;
    let got: Vec<u64> = rows.iter().map(|row| row.rank).collect();
    if got != ranks {
        return Err("fail web rank order".to_string());
    }
    Ok(())
}

fn web_parent_lists(store: &mut yomi_web::WebStore) -> Result<(), String> {
    use yomi_core::{DbOp, ParentWrite, RankWrite};
    use yomi_id::{EntityKey, EntityKind};
    use yomi_query::{QueryEngine, QuerySpec};
    use yomi_storage::EntityParentWrite;

    let child = EntityKey {
        kind: EntityKind(1),
        local_raw: 9,
    };
    let parent_a = EntityKey {
        kind: EntityKind(1),
        local_raw: 8,
    };
    let parent_b = EntityKey {
        kind: EntityKind(1),
        local_raw: 7,
    };
    store
        .write_tx(|tx| {
            tx.put_entity(
                1,
                9,
                b"seed",
                EntityParentWrite::Set { kind: 1, local: 8 },
                yomi_storage::EntityRankWrite::Keep,
            )
        })
        .map_err(|err| format!("fail web parent seed {err:?}"))?;
    let scanned = store
        .read_tx(|rx| rx.list_entities(1, Some((1, 8)), 8))
        .map_err(|err| format!("fail web list scan {err:?}"))?;
    if scanned.len() != 1 || scanned[0].local != 9 || scanned[0].rank != 9 {
        return Err("fail web list scan".to_string());
    }
    web_rank_order(store)?;

    let mut engine = QueryEngine::new();
    let list_a = engine
        .subscribe(QuerySpec::List {
            kind: EntityKind(1),
            parent: Some(parent_a),
        })
        .map_err(|_| "fail web parent subscribe a".to_string())?;
    let list_b = engine
        .subscribe(QuerySpec::List {
            kind: EntityKind(1),
            parent: Some(parent_b),
        })
        .map_err(|_| "fail web parent subscribe b".to_string())?;
    drain_web(store, &mut engine)?;

    apply_web(
        store,
        &mut engine,
        &DbOp::Put {
            key: child,
            parent: ParentWrite::Keep,
            rank: RankWrite::Keep,
            bytes: b"keep".to_vec(),
        },
    )?;
    let notes = drain_web(store, &mut engine)?;
    if notes.len() != 1 || notes[0] != list_a {
        return Err("fail web keep dirty".to_string());
    }

    apply_web(
        store,
        &mut engine,
        &DbOp::Put {
            key: child,
            parent: ParentWrite::Set(parent_b),
            rank: RankWrite::Keep,
            bytes: b"set".to_vec(),
        },
    )?;
    let notes = drain_web(store, &mut engine)?;
    if notes.len() != 2 || !notes.contains(&list_a) || !notes.contains(&list_b) {
        return Err("fail web set dirty".to_string());
    }

    apply_web(
        store,
        &mut engine,
        &DbOp::Put {
            key: child,
            parent: ParentWrite::Clear,
            rank: RankWrite::Keep,
            bytes: b"clear".to_vec(),
        },
    )?;
    let notes = drain_web(store, &mut engine)?;
    if notes.len() != 1 || notes[0] != list_b {
        return Err("fail web clear dirty".to_string());
    }
    Ok(())
}

fn apply_web(
    store: &mut yomi_web::WebStore,
    engine: &mut yomi_query::QueryEngine,
    op: &yomi_core::DbOp,
) -> Result<(), String> {
    use yomi_core::{DbOp, ParentWrite};
    use yomi_id::{EntityKey, EntityKind};
    use yomi_query::AppliedOp;
    use yomi_storage::{EntityParentWrite, EntityWriteOp, apply_entity_ops};

    store
        .write_tx(|tx| {
            let storage = [match op {
                DbOp::Put {
                    key,
                    parent,
                    rank,
                    bytes,
                } => EntityWriteOp::Put {
                    kind: key.kind.0,
                    local: key.local_raw,
                    parent: match parent {
                        ParentWrite::Keep => EntityParentWrite::Keep,
                        ParentWrite::Set(parent) => EntityParentWrite::Set {
                            kind: parent.kind.0,
                            local: parent.local_raw,
                        },
                        ParentWrite::Clear => EntityParentWrite::Clear,
                    },
                    rank: match rank {
                        yomi_core::RankWrite::Keep => yomi_storage::EntityRankWrite::Keep,
                        yomi_core::RankWrite::Set(rank) => {
                            yomi_storage::EntityRankWrite::Set(*rank)
                        }
                    },
                    bytes,
                },
                DbOp::Delete { key } => EntityWriteOp::Delete {
                    kind: key.kind.0,
                    local: key.local_raw,
                },
            }];
            let mut noted = None;
            apply_entity_ops(tx, &storage, |applied, stored| {
                let key = match *applied {
                    EntityWriteOp::Put { kind, local, .. }
                    | EntityWriteOp::Delete { kind, local } => EntityKey {
                        kind: EntityKind(kind),
                        local_raw: local,
                    },
                };
                let write = match op {
                    DbOp::Put { parent, .. } => *parent,
                    DbOp::Delete { .. } => ParentWrite::Keep,
                };
                noted = Some(AppliedOp {
                    key,
                    write,
                    previous: stored.previous.map(|(kind, local)| EntityKey {
                        kind: EntityKind(kind),
                        local_raw: local,
                    }),
                });
            })?;
            if let Some(note) = noted {
                engine.note_applied(&[note]);
            }
            Ok(())
        })
        .map_err(|err| format!("fail web parent apply {err:?}"))
}

struct StoreRows<'a>(&'a dyn yomi_storage::StoreRead);

impl yomi_query::QueryRows for StoreRows<'_> {
    fn entity_bytes(
        &self,
        key: yomi_id::EntityKey,
    ) -> Result<Option<Vec<u8>>, yomi_storage::StorageError> {
        self.0.entity_bytes(key.kind.0, key.local_raw)
    }

    fn entity_rev(
        &self,
        key: yomi_id::EntityKey,
    ) -> Result<Option<u64>, yomi_storage::StorageError> {
        self.0.entity_rev(key.kind.0, key.local_raw)
    }

    fn list_entities(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<yomi_id::EntityKey>,
        limit: u32,
    ) -> Result<Vec<yomi_query::ListedRow>, yomi_storage::StorageError> {
        yomi_query::QueryRows::list_entities(self.0, kind, parent, limit)
    }

    fn entity_row_into(
        &self,
        key: yomi_id::EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, yomi_storage::StorageError> {
        self.0.entity_row_into(key.kind.0, key.local_raw, out)
    }

    fn visit_entities(
        &self,
        kind: yomi_id::EntityKind,
        parent: Option<yomi_id::EntityKey>,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, &[u8]),
    ) -> Result<(), yomi_storage::StorageError> {
        let parent = parent.map(|key| (key.kind.0, key.local_raw));
        self.0.visit_entities(kind.0, parent, limit, visit)
    }
}

fn drain_web(
    store: &yomi_web::WebStore,
    engine: &mut yomi_query::QueryEngine,
) -> Result<Vec<yomi_query::QueryId>, String> {
    let ws = yomi_core::WorkingSet::new();
    let mut deltas = Vec::new();
    store
        .read_tx(|rx| {
            engine.drain_deltas(&ws, &StoreRows(rx), &mut deltas)?;
            Ok(())
        })
        .map_err(|err| format!("fail web parent drain {err:?}"))?;
    Ok(deltas.into_iter().map(|delta| delta.query_id).collect())
}
