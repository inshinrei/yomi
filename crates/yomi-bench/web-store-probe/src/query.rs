use yomi_core::{ParentWrite, RankWrite};
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{AppliedOp, QueryEngine, QuerySpec};
use yomi_storage::{EntityParentWrite, EntityRankWrite, StoragePort};
use yomi_web::WebStore;

use crate::query_rows::StoreRows;
use crate::{now_ms, open_profile, percentile_ms, prepare};

const ITEM: EntityKind = EntityKind(1);
const SETTINGS: EntityKind = EntityKind(2);
const OTHER: EntityKind = EntityKind(3);
const CHAT: EntityKind = EntityKind(9);
const ROWS: u64 = 5_000;
const QUERIES: usize = 10;
const WARMUP: u64 = 8;
const SAMPLES: usize = 100;
const BATCH: u64 = 20;
const P99_LIMIT_MS: f64 = 0.80;

pub(crate) async fn query_line() -> Result<String, String> {
    let mut store = open_profile("query")
        .await
        .map_err(|err| format!("fail query open {err:?}"))?;
    prepare(&mut store).map_err(|err| format!("fail query migrate {err:?}"))?;
    seed(&mut store)?;
    let mut engine = QueryEngine::new();
    subscribe(&mut engine)?;
    let mut deltas = Vec::with_capacity(QUERIES);
    drain(&store, &mut engine, &mut deltas)?;
    for tick in 1..=WARMUP {
        mutate(&mut store, tick)?;
        note(&mut engine);
        drain(&store, &mut engine, &mut deltas)?;
    }
    let mut samples = Vec::with_capacity(SAMPLES);
    let mut tick = WARMUP;
    for _ in 0..SAMPLES {
        let mut acc = 0.0;
        for _ in 0..BATCH {
            tick += 1;
            mutate(&mut store, tick)?;
            let start = now_ms();
            note(&mut engine);
            drain(&store, &mut engine, &mut deltas)?;
            acc += now_ms() - start;
            let _ = deltas.len();
        }
        samples.push(acc / BATCH as f64);
    }
    let _ = store.quiesce(5_000);
    let Some(p99) = percentile_ms(&samples, 99) else {
        return Err("fail query p99".to_string());
    };
    let Some(p50) = percentile_ms(&samples, 50) else {
        return Err("fail query p50".to_string());
    };
    if p99 > P99_LIMIT_MS {
        return Err(format!(
            "fail query p99_query_ms {p99:.3} p50_query_ms {p50:.3} over {P99_LIMIT_MS:.2}"
        ));
    }
    Ok(format!(
        "ok query p99_query_ms {p99:.3} p50_query_ms {p50:.3} n {} batch {BATCH} timer_ms 0.1",
        samples.len()
    ))
}

fn seed(store: &mut WebStore) -> Result<(), String> {
    store
        .write_tx(|tx| {
            for local in 1..=ROWS {
                tx.put_entity(
                    ITEM.0,
                    local,
                    b"row-bytes-16b!!",
                    EntityParentWrite::Set {
                        kind: CHAT.0,
                        local: ((local - 1) % 4) + 1,
                    },
                    EntityRankWrite::Keep,
                )?;
            }
            tx.put_entity(
                SETTINGS.0,
                1,
                b"setting",
                EntityParentWrite::Keep,
                EntityRankWrite::Keep,
            )?;
            tx.put_entity(
                OTHER.0,
                1,
                b"other",
                EntityParentWrite::Keep,
                EntityRankWrite::Keep,
            )?;
            Ok(())
        })
        .map_err(|err| format!("fail query seed {err:?}"))
}

fn subscribe(engine: &mut QueryEngine) -> Result<(), String> {
    let specs = [
        QuerySpec::List {
            kind: ITEM,
            parent: None,
        },
        QuerySpec::List {
            kind: ITEM,
            parent: Some(parent(1)),
        },
        QuerySpec::List {
            kind: ITEM,
            parent: Some(parent(2)),
        },
        QuerySpec::List {
            kind: ITEM,
            parent: Some(parent(3)),
        },
        QuerySpec::List {
            kind: SETTINGS,
            parent: None,
        },
        QuerySpec::Key { key: key(ITEM, 1) },
        QuerySpec::Key { key: key(ITEM, 2) },
        QuerySpec::Key {
            key: key(SETTINGS, 1),
        },
        QuerySpec::List {
            kind: OTHER,
            parent: None,
        },
        QuerySpec::List {
            kind: ITEM,
            parent: Some(parent(4)),
        },
    ];
    for spec in specs {
        engine
            .subscribe(spec)
            .map_err(|_| "fail query subscribe".to_string())?;
    }
    Ok(())
}

fn mutate(store: &mut WebStore, tick: u64) -> Result<(), String> {
    let payload = if tick % 2 == 0 {
        b"aaaaaaaaaaaaaaa".as_slice()
    } else {
        b"bbbbbbbbbbbbbbb".as_slice()
    };
    store
        .write_tx(|tx| {
            tx.put_entity(
                ITEM.0,
                1,
                payload,
                EntityParentWrite::Keep,
                EntityRankWrite::Keep,
            )
        })
        .map_err(|err| format!("fail query mutate {err:?}"))
}

fn note(engine: &mut QueryEngine) {
    engine.note_applied(&[AppliedOp {
        key: key(ITEM, 1),
        write: ParentWrite::Keep,
        rank: RankWrite::Keep,
        previous: Some(parent(1)),
        delete: false,
    }]);
}

fn drain(
    store: &WebStore,
    engine: &mut QueryEngine,
    deltas: &mut Vec<yomi_query::Delta>,
) -> Result<(), String> {
    store
        .read_tx(|rx| engine.drain_deltas(&StoreRows(rx), deltas))
        .map_err(|err| format!("fail query drain {err:?}"))
}

fn key(kind: EntityKind, local: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: local,
    }
}

fn parent(local: u64) -> EntityKey {
    key(CHAT, local)
}
