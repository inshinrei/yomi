#![cfg(all(not(target_arch = "wasm32"), not(miri)))]

use std::hint::black_box;
use std::path::Path;

use yomi_apple::NativeStore;
use yomi_core::{ParentWrite, RankWrite};
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{AppliedOp, Delta, QueryEngine, QueryRows, QuerySpec};
use yomi_storage::{
    EntityParentWrite, EntityRankWrite, ID_MIGRATIONS, SCHEMA_VERSION, StoragePort,
};

use crate::alloc::AllocTag;
use crate::honesty;
use crate::query_ivm_store::{Scratch, StoreRows, clock, elapsed_ns};

pub const QUERY_COUNT: usize = 10;
pub const WARMUP: u16 = 8;
pub const SAMPLES: usize = 100;
pub const CI_SEED: u64 = 0xF030;
pub const CI_DRAWS: u16 = 256;
pub const P99_LIMIT_NS: u64 = 250_000;
pub const DATASET_GATE: u64 = 5_000;

const ITEM: EntityKind = EntityKind(1);
const SETTINGS: EntityKind = EntityKind(2);
const OTHER: EntityKind = EntityKind(3);
const CHAT: EntityKind = EntityKind(9);
const PARENTS: u64 = 4;
const PAYLOAD: &[u8] = b"row-bytes-16b!!";

#[derive(Clone, Copy)]
pub enum Mix {
    Realistic,
    AllDirty,
}

impl Mix {
    pub fn name(self) -> &'static str {
        match self {
            Self::Realistic => "realistic",
            Self::AllDirty => "all-dirty",
        }
    }
}

pub struct SizeReport {
    pub rows: u64,
    pub mix: Mix,
    pub a: ArmReport,
    pub b: ArmReport,
    pub interest_ns: u64,
    pub sql_dirty_ns: u64,
    pub sql_all_ns: u64,
}

pub struct ArmReport {
    pub samples: Vec<u64>,
    pub before: [(u64, u64); 5],
    pub after: [(u64, u64); 5],
}

pub fn run_size(rows: u64, mix: Mix) -> Result<SizeReport, i32> {
    let scratch = Scratch::create(&format!("{rows}-{}", mix.name()));
    let mut store = open(scratch.path())?;
    seed(&mut store, rows)?;
    let mut engine_a = QueryEngine::new();
    let mut engine_b = QueryEngine::new();
    subscribe(&mut engine_a, mix)?;
    subscribe(&mut engine_b, mix)?;
    let mut deltas_a = Vec::with_capacity(QUERY_COUNT);
    let mut deltas_b = Vec::with_capacity(QUERY_COUNT);
    drain(&store, &mut engine_a, &mut deltas_a)?;
    drain(&store, &mut engine_b, &mut deltas_b)?;

    let mut tick = 0u64;
    for _ in 0..WARMUP {
        tick = tick.wrapping_add(1);
        mutate_payload(&mut store, tick)?;
        arm_a(&mut engine_a);
        drain(&store, &mut engine_a, &mut deltas_a)?;
        arm_b(&mut engine_b, mix);
        drain(&store, &mut engine_b, &mut deltas_b)?;
        black_box((deltas_a.len(), deltas_b.len()));
    }

    let a = sample_arm(
        &mut store,
        &mut engine_a,
        &mut deltas_a,
        &mut tick,
        true,
        mix,
    )?;
    let b = sample_arm(
        &mut store,
        &mut engine_b,
        &mut deltas_b,
        &mut tick,
        false,
        mix,
    )?;
    let (interest_ns, sql_dirty_ns, sql_all_ns) = components(&mut store, mix)?;
    Ok(SizeReport {
        rows,
        mix,
        a,
        b,
        interest_ns,
        sql_dirty_ns,
        sql_all_ns,
    })
}

fn sample_arm(
    store: &mut NativeStore,
    engine: &mut QueryEngine,
    deltas: &mut Vec<Delta>,
    tick: &mut u64,
    ivm: bool,
    mix: Mix,
) -> Result<ArmReport, i32> {
    let mut samples = vec![0u64; SAMPLES];
    let before = snap();
    for sample in &mut samples {
        *tick = tick.wrapping_add(1);
        mutate_payload(store, *tick)?;
        let start = clock();
        if ivm {
            arm_a(engine);
        } else {
            arm_b(engine, mix);
        }
        drain(store, engine, deltas)?;
        *sample = elapsed_ns(start);
        black_box(deltas.len());
    }
    let after = snap();
    Ok(ArmReport {
        samples,
        before,
        after,
    })
}

fn components(store: &mut NativeStore, mix: Mix) -> Result<(u64, u64, u64), i32> {
    let mut engine = QueryEngine::new();
    subscribe(&mut engine, mix)?;
    let mut deltas = Vec::with_capacity(QUERY_COUNT);
    drain(store, &mut engine, &mut deltas)?;
    let mut interest = [0u64; 32];
    let mut sql_dirty = [0u64; 32];
    let mut sql_all = [0u64; 32];
    for i in 0..32 {
        mutate_payload(store, i as u64 + 1)?;
        let start = clock();
        arm_a(&mut engine);
        interest[i] = elapsed_ns(start);
        drain(store, &mut engine, &mut deltas)?;

        let start = clock();
        visit_specs(store, dirty_specs(mix))?;
        sql_dirty[i] = elapsed_ns(start);

        let start = clock();
        visit_specs(store, &specs(mix))?;
        sql_all[i] = elapsed_ns(start);
    }
    Ok((median(&interest), median(&sql_dirty), median(&sql_all)))
}

fn visit_specs(store: &NativeStore, specs: &[QuerySpec]) -> Result<(), i32> {
    store
        .read_tx(|rx| {
            let rows = StoreRows(rx);
            let mut bytes = Vec::new();
            for spec in specs {
                match *spec {
                    QuerySpec::Key { key } => {
                        let _ = rows.entity_row_into(key, &mut bytes)?;
                    }
                    QuerySpec::List { kind, parent } => {
                        rows.visit_entities(kind, parent, 256, &mut |_l, _r, payload| {
                            black_box(payload.len());
                        })?;
                    }
                }
            }
            Ok(())
        })
        .map_err(|_| 1)
}

pub fn spread_of(samples: &[u64]) -> Option<honesty::Spread> {
    honesty::spread(samples, CI_SEED, CI_DRAWS)
}

fn subscribe(engine: &mut QueryEngine, mix: Mix) -> Result<(), i32> {
    for spec in specs(mix) {
        engine.subscribe(spec).map_err(|_| 1)?;
    }
    Ok(())
}

fn arm_a(engine: &mut QueryEngine) {
    engine.note_applied(&[AppliedOp {
        key: key(ITEM, 1),
        write: ParentWrite::Keep,
        rank: RankWrite::Keep,
        previous: Some(parent(1)),
        delete: false,
    }]);
}

fn arm_b(engine: &mut QueryEngine, mix: Mix) {
    match mix {
        Mix::Realistic => {
            engine.mark_dirty(&[key(ITEM, 1), key(ITEM, 2), key(SETTINGS, 1), key(OTHER, 1)])
        }
        Mix::AllDirty => engine.mark_dirty(&[key(ITEM, 1)]),
    }
}

fn mutate_payload(store: &mut NativeStore, tick: u64) -> Result<(), i32> {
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
        .map_err(|_| 1)
}

fn seed(store: &mut NativeStore, rows: u64) -> Result<(), i32> {
    store
        .write_tx(|tx| {
            for local in 1..=rows {
                tx.put_entity(
                    ITEM.0,
                    local,
                    PAYLOAD,
                    EntityParentWrite::Set {
                        kind: CHAT.0,
                        local: ((local - 1) % PARENTS) + 1,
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
        .map_err(|_| 1)
}

fn drain(
    store: &NativeStore,
    engine: &mut QueryEngine,
    deltas: &mut Vec<Delta>,
) -> Result<(), i32> {
    store
        .read_tx(|rx| engine.drain_deltas(&StoreRows(rx), deltas))
        .map_err(|_| 1)
}

fn open(path: &Path) -> Result<NativeStore, i32> {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).map_err(|_| 1)?;
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .map_err(|_| 1)?;
    Ok(store)
}

fn specs(mix: Mix) -> [QuerySpec; QUERY_COUNT] {
    match mix {
        Mix::Realistic => [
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
        ],
        Mix::AllDirty => {
            [QuerySpec::List {
                kind: ITEM,
                parent: None,
            }; QUERY_COUNT]
        }
    }
}

fn dirty_specs(mix: Mix) -> &'static [QuerySpec] {
    match mix {
        Mix::Realistic => &REALISTIC_DIRTY,
        Mix::AllDirty => &ALL_DIRTY_LIST,
    }
}

const REALISTIC_DIRTY: [QuerySpec; 3] = [
    QuerySpec::List {
        kind: ITEM,
        parent: None,
    },
    QuerySpec::List {
        kind: ITEM,
        parent: Some(EntityKey {
            kind: CHAT,
            local_raw: 1,
        }),
    },
    QuerySpec::Key {
        key: EntityKey {
            kind: ITEM,
            local_raw: 1,
        },
    },
];

const ALL_DIRTY_LIST: [QuerySpec; 10] = [QuerySpec::List {
    kind: ITEM,
    parent: None,
}; 10];

fn key(kind: EntityKind, local: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: local,
    }
}

fn parent(local: u64) -> EntityKey {
    key(CHAT, local)
}

fn median(samples: &[u64]) -> u64 {
    let mut ordered = samples.to_vec();
    ordered.sort_unstable();
    ordered[ordered.len() / 2]
}

fn snap() -> [(u64, u64); 5] {
    [
        (AllocTag::Ours.count(), AllocTag::Ours.live_bytes()),
        (AllocTag::Scratch.count(), AllocTag::Scratch.live_bytes()),
        (AllocTag::Storage.count(), AllocTag::Storage.live_bytes()),
        (AllocTag::Wire.count(), AllocTag::Wire.live_bytes()),
        (AllocTag::Host.count(), AllocTag::Host.live_bytes()),
    ]
}
