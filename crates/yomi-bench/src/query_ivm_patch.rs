#![cfg(all(not(target_arch = "wasm32"), not(miri)))]

use std::hint::black_box;

use yomi_apple::NativeStore;
use yomi_core::{ParentWrite, RankWrite};
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{AppliedOp, Delta, QueryEngine, QuerySpec};
use yomi_storage::{
    EntityParentWrite, EntityRankWrite, ID_MIGRATIONS, SCHEMA_VERSION, StoragePort,
};

use crate::query_ivm::{CI_DRAWS, CI_SEED, SAMPLES, WARMUP, spread_of};
use crate::query_ivm_store::{Scratch, StoreRows, clock, elapsed_ns};

const ITEM: EntityKind = EntityKind(1);
const CHAT: EntityKind = EntityKind(9);
const ROWS: u64 = 5_000;
const LISTS: usize = 10;

pub fn run_patch_cap() -> Result<(), i32> {
    for writes in [1usize, 16, 64, 160, 192, 256] {
        let (patch, scan) = measure(writes)?;
        let patch = spread_of(&patch).ok_or(1)?;
        let scan = spread_of(&scan).ok_or(1)?;
        println!(
            "patch-cap writes {writes} patch median_ns {} p99_ns {} scan median_ns {} p99_ns {}",
            patch.median_ns, patch.p99_ns, scan.median_ns, scan.p99_ns
        );
    }
    Ok(())
}

fn measure(writes: usize) -> Result<(Vec<u64>, Vec<u64>), i32> {
    let scratch = Scratch::create(&format!("patch-{writes}"));
    let mut store = open(scratch.path())?;
    seed(&mut store)?;
    let mut patch_engine = QueryEngine::new();
    let mut scan_engine = QueryEngine::new();
    subscribe(&mut patch_engine)?;
    subscribe(&mut scan_engine)?;
    let mut deltas = Vec::with_capacity(LISTS);
    drain(&store, &mut patch_engine, &mut deltas)?;
    drain(&store, &mut scan_engine, &mut deltas)?;

    let mut tick = 0u64;
    for _ in 0..WARMUP {
        tick = tick.wrapping_add(1);
        mutate_n(&mut store, writes, tick)?;
        note_patch(&mut patch_engine, writes);
        drain(&store, &mut patch_engine, &mut deltas)?;
        note_scan(&mut scan_engine, writes);
        drain(&store, &mut scan_engine, &mut deltas)?;
    }

    let mut patch_samples = vec![0u64; SAMPLES];
    let mut scan_samples = vec![0u64; SAMPLES];
    for sample in &mut patch_samples {
        tick = tick.wrapping_add(1);
        mutate_n(&mut store, writes, tick)?;
        let start = clock();
        note_patch(&mut patch_engine, writes);
        drain(&store, &mut patch_engine, &mut deltas)?;
        *sample = elapsed_ns(start);
        black_box(deltas.len());
    }
    for sample in &mut scan_samples {
        tick = tick.wrapping_add(1);
        mutate_n(&mut store, writes, tick)?;
        let start = clock();
        note_scan(&mut scan_engine, writes);
        drain(&store, &mut scan_engine, &mut deltas)?;
        *sample = elapsed_ns(start);
        black_box(deltas.len());
    }
    let _ = (CI_SEED, CI_DRAWS);
    Ok((patch_samples, scan_samples))
}

fn subscribe(engine: &mut QueryEngine) -> Result<(), i32> {
    for _ in 0..LISTS {
        engine
            .subscribe(QuerySpec::List {
                kind: ITEM,
                parent: None,
            })
            .map_err(|_| 1)?;
    }
    Ok(())
}

fn note_patch(engine: &mut QueryEngine, writes: usize) {
    let ops: Vec<AppliedOp> = (1..=writes as u64)
        .map(|local| AppliedOp {
            key: key(local),
            write: ParentWrite::Keep,
            rank: RankWrite::Keep,
            previous: Some(parent()),
            delete: false,
        })
        .collect();
    engine.note_applied(&ops);
}

fn note_scan(engine: &mut QueryEngine, writes: usize) {
    let keys: Vec<EntityKey> = (1..=writes as u64).map(key).collect();
    engine.mark_dirty(&keys);
}

fn mutate_n(store: &mut NativeStore, writes: usize, tick: u64) -> Result<(), i32> {
    let payload = if tick % 2 == 0 {
        b"aaaaaaaaaaaaaaa".as_slice()
    } else {
        b"bbbbbbbbbbbbbbb".as_slice()
    };
    store
        .write_tx(|tx| {
            for local in 1..=writes as u64 {
                tx.put_entity(
                    ITEM.0,
                    local,
                    payload,
                    EntityParentWrite::Keep,
                    EntityRankWrite::Keep,
                )?;
            }
            Ok(())
        })
        .map_err(|_| 1)
}

fn seed(store: &mut NativeStore) -> Result<(), i32> {
    store
        .write_tx(|tx| {
            for local in 1..=ROWS {
                tx.put_entity(
                    ITEM.0,
                    local,
                    b"row-bytes-16b!!",
                    EntityParentWrite::Set {
                        kind: CHAT.0,
                        local: 1,
                    },
                    EntityRankWrite::Keep,
                )?;
            }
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

fn open(path: &std::path::Path) -> Result<NativeStore, i32> {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).map_err(|_| 1)?;
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .map_err(|_| 1)?;
    Ok(store)
}

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: ITEM,
        local_raw: local,
    }
}

fn parent() -> EntityKey {
    EntityKey {
        kind: CHAT,
        local_raw: 1,
    }
}
