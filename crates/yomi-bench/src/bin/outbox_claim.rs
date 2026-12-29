#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

#[cfg(not(target_arch = "wasm32"))]
#[path = "outbox_claim_support.rs"]
mod support;

#[cfg(not(target_arch = "wasm32"))]
use support::{
    Arm, EXPIRED, PREFIX, ROWS, RUNS, SAMPLES, Scratch, WARMUP, assert_late_shape, commit_sha,
    count_expired, cpu_name, measure_now, open_filled, open_recovery, percentile, report,
    snapshot_read, time_claim, timed_rollback, warm_claims_nothing, warm_now,
};
#[cfg(not(target_arch = "wasm32"))]
use yomi_apple::NativeStore;
#[cfg(not(target_arch = "wasm32"))]
use yomi_outbox::OutboxWorker;
#[cfg(not(target_arch = "wasm32"))]
use yomi_storage::StoragePort;

fn main() {
    std::process::exit(run());
}

#[cfg(target_arch = "wasm32")]
fn run() -> i32 {
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn run() -> i32 {
    eprintln!("commit {}", commit_sha());
    eprintln!("cpu {}", cpu_name());
    eprintln!("os {}", std::env::consts::OS);
    if let Err(code) = measure_due_burst() {
        return code;
    }
    if let Err(code) = measure_prefix_recovery() {
        return code;
    }
    for (name, kind) in [
        ("all-ready", Arm::AllReady),
        ("backed-off-prefix", Arm::Prefix),
        ("twelve-k-due", Arm::Due),
        ("late-due", Arm::LateDue),
        ("late-expired-lease", Arm::LateLease),
    ] {
        if let Err(code) = discard_cold_run(name, kind) {
            return code;
        }
        if let Err(code) = measure_arm(name, kind) {
            return code;
        }
    }
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn measure_arm(name: &str, kind: Arm) -> Result<(), i32> {
    let mut pooled = Vec::new();
    let mut allocs = 0u64;
    for run in 0..RUNS {
        let now = measure_now(kind);
        let scratch = Scratch::create(&format!("{name}-{run}"));
        let mut store = open_filled(&scratch.path, kind)?;
        let mut worker = OutboxWorker::with_defaults();
        if matches!(kind, Arm::LateDue | Arm::LateLease) {
            assert_late_shape(&store, kind, now)?;
            warm_claims_nothing(&mut store, &mut worker, warm_now(kind))?;
            let mut samples = [0u64; SAMPLES];
            for sample in &mut samples {
                let (elapsed, claim_allocs) =
                    timed_rollback(&mut store, &mut worker, warm_now(kind), now, ROWS)?;
                *sample = elapsed;
                allocs = allocs.saturating_add(claim_allocs);
            }
            pooled.extend_from_slice(&samples);
            eprintln!(
                "run {run} {name} p50 {} p99 {}",
                percentile(&samples, 50),
                percentile(&samples, 99)
            );
            continue;
        }
        if matches!(kind, Arm::AllReady) {
            warm_steady(&mut store, &mut worker, now)?;
        }
        if matches!(kind, Arm::Prefix) {
            let expired = count_expired(&store, now)?;
            if expired != EXPIRED {
                eprintln!("expired leases {expired} != {EXPIRED}");
                return Err(4);
            }
            warm_steady(&mut store, &mut worker, now)?;
            commit_recovery(&mut store, &mut worker, now)?;
        }
        if matches!(kind, Arm::Due) {
            warm_claims_nothing(&mut store, &mut worker, warm_now(kind))?;
            commit_recovery(&mut store, &mut worker, now)?;
        }
        let (samples, run_allocs) = measure_steady(&mut store, &mut worker, now)?;
        allocs = allocs.saturating_add(run_allocs);
        pooled.extend_from_slice(&samples);
        eprintln!(
            "run {run} {name} p50 {} p99 {}",
            percentile(&samples, 50),
            percentile(&samples, 99)
        );
    }
    let claims = (RUNS * SAMPLES) as u64;
    report(name, &pooled, allocs / claims);
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn measure_steady(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    now: u64,
) -> Result<([u64; SAMPLES], u64), i32> {
    let mut samples = [0u64; SAMPLES];
    let mut allocs = 0u64;
    store
        .write_tx(|tx| {
            for _ in 0..WARMUP {
                time_claim(tx, worker, now, None)?;
            }
            for sample in &mut samples {
                let (elapsed, claim_allocs) = time_claim(tx, worker, now, None)?;
                *sample = elapsed;
                allocs = allocs.saturating_add(claim_allocs);
            }
            Ok(())
        })
        .map_err(|_| 2)?;
    Ok((samples, allocs))
}

#[cfg(not(target_arch = "wasm32"))]
fn warm_steady(store: &mut NativeStore, worker: &mut OutboxWorker, now: u64) -> Result<(), i32> {
    let before = store.read_tx(|rx| snapshot_read(rx)).map_err(|_| 2)?;
    let mut claimed = false;
    let rolled: Result<(), yomi_storage::StorageError> = store.write_tx(|tx| {
        claimed = worker.claim_next(tx, now, true)?.is_some();
        Err(yomi_storage::StorageError::Constraint)
    });
    let after = store.read_tx(|rx| snapshot_read(rx)).map_err(|_| 2)?;
    if rolled.is_ok() || !claimed || before != after {
        return Err(2);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn commit_recovery(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    now: u64,
) -> Result<(), i32> {
    store
        .write_tx(|tx| {
            time_claim(tx, worker, now, None)?;
            Ok(())
        })
        .map_err(|_| 2)
}

#[cfg(not(target_arch = "wasm32"))]
fn measure_prefix_recovery() -> Result<(), i32> {
    let mut pooled = Vec::new();
    let mut allocs = 0u64;
    for run in 0..RUNS {
        let scratch = Scratch::create(&format!("prefix-recovery-{run}"));
        let mut store = open_recovery(&scratch.path)?;
        let mut worker = OutboxWorker::with_defaults();
        let now = measure_now(Arm::Prefix);
        let expired = count_expired(&store, now)?;
        if expired != EXPIRED {
            eprintln!("expired leases {expired} != {EXPIRED}");
            return Err(4);
        }
        warm_claims_nothing(&mut store, &mut worker, ROWS)?;
        warm_recovery(&mut store, &mut worker, now)?;
        let mut samples = [0u64; SAMPLES];
        for sample in &mut samples {
            let (elapsed, claim_allocs) =
                timed_rollback(&mut store, &mut worker, ROWS, now, PREFIX + 1)?;
            *sample = elapsed;
            allocs = allocs.saturating_add(claim_allocs);
        }
        pooled.extend_from_slice(&samples);
        eprintln!(
            "run {run} prefix-recovery p50 {} p99 {}",
            percentile(&samples, 50),
            percentile(&samples, 99)
        );
    }
    report("prefix-recovery", &pooled, allocs / (RUNS * SAMPLES) as u64);
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn warm_recovery(store: &mut NativeStore, worker: &mut OutboxWorker, now: u64) -> Result<(), i32> {
    for _ in 0..WARMUP {
        timed_rollback(store, worker, ROWS, now, PREFIX + 1)?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn measure_due_burst() -> Result<(), i32> {
    let mut samples = [0u64; RUNS];
    let mut allocs = 0u64;
    for (run, sample) in samples.iter_mut().enumerate() {
        let scratch = Scratch::create(&format!("due-burst-{run}"));
        let mut store = open_filled(&scratch.path, Arm::Due)?;
        let mut worker = OutboxWorker::with_defaults();
        warm_claims_nothing(&mut store, &mut worker, warm_now(Arm::Due))?;
        let mut claim_allocs = 0u64;
        store
            .write_tx(|tx| {
                if worker.claim_next(tx, warm_now(Arm::Due), true)?.is_some() {
                    return Err(yomi_storage::StorageError::Constraint);
                }
                let (elapsed, counted) =
                    time_claim(tx, &mut worker, measure_now(Arm::Due), Some(1))?;
                *sample = elapsed;
                claim_allocs = counted;
                Ok(())
            })
            .map_err(|_| 2)?;
        allocs = allocs.saturating_add(claim_allocs);
        eprintln!("burst run {run} twelve-k-due first claim {sample}");
    }
    report("twelve-k-due-burst", &samples, allocs / RUNS as u64);
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn discard_cold_run(name: &str, kind: Arm) -> Result<(), i32> {
    let scratch = Scratch::create(&format!("{name}-cold"));
    let mut store = open_filled(&scratch.path, kind)?;
    let mut worker = OutboxWorker::with_defaults();
    let now = measure_now(kind);
    store
        .write_tx(|tx| {
            for _ in 0..WARMUP {
                let _ = time_claim(tx, &mut worker, now, None);
            }
            Ok(())
        })
        .map_err(|_| 2)?;
    eprintln!("discarded cold warmup {name}");
    Ok(())
}
