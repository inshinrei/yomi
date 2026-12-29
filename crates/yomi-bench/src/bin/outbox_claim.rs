#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

#[cfg(not(target_arch = "wasm32"))]
use std::hint::black_box;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use yomi_apple::NativeStore;
#[cfg(not(target_arch = "wasm32"))]
use yomi_bench::alloc::AllocTag;
#[cfg(not(target_arch = "wasm32"))]
use yomi_outbox::OutboxWorker;
#[cfg(not(target_arch = "wasm32"))]
use yomi_storage::{ID_MIGRATIONS, OutboxInsert, SCHEMA_VERSION, StoragePort};

const ROWS: u64 = 12_000;
const PREFIX: u64 = 11_000;
const LATE: u64 = ROWS - 1;
const EXPIRED: u64 = 200;
const SAMPLES: usize = 256;
const WARMUP: usize = 16;
const RUNS: usize = 5;
const CI_DRAWS: usize = 256;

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
#[derive(Clone, Copy)]
enum Arm {
    AllReady,
    Prefix,
    Due,
    LateDue,
    LateLease,
}

#[cfg(not(target_arch = "wasm32"))]
fn measure_arm(name: &str, kind: Arm) -> Result<(), i32> {
    let mut pooled = Vec::new();
    let mut allocs = 0u64;
    for run in 0..RUNS {
        let scratch = Scratch::create(&format!("{name}-{run}"));
        let mut store = open_filled(scratch.path(), kind)?;
        let mut worker = OutboxWorker::with_defaults();
        let now = measure_now(kind);
        if matches!(kind, Arm::Prefix) {
            let expired = count_expired(&store, now)?;
            if expired != EXPIRED {
                eprintln!("expired leases {expired} != {EXPIRED}");
                return Err(4);
            }
        }
        if matches!(kind, Arm::LateDue | Arm::LateLease) {
            assert_late_shape(&store, kind, now)?;
        }
        let mut before = AllocTag::Ours.count() + AllocTag::Storage.count();
        let mut samples = [0u64; SAMPLES];
        store
            .write_tx(|tx| {
                for _ in 0..WARMUP {
                    let claimed = worker.claim_next(tx, now, true)?;
                    black_box(claimed.as_ref().map(|(meta, _, _)| meta.seq_id()));
                    rearm_late(tx, kind, now, claimed)?;
                }
                if matches!(kind, Arm::LateDue | Arm::LateLease) {
                    before = AllocTag::Ours.count() + AllocTag::Storage.count();
                }
                for sample in &mut samples {
                    let start = now_instant();
                    let claimed = worker.claim_next(tx, now, true)?;
                    *sample = elapsed_ps(start);
                    black_box(claimed.as_ref().map(|(meta, _, _)| meta.seq_id()));
                    rearm_late(tx, kind, now, claimed)?;
                }
                Ok(())
            })
            .map_err(|_| 2)?;
        let after = AllocTag::Ours.count() + AllocTag::Storage.count();
        let claims = if matches!(kind, Arm::LateDue | Arm::LateLease) {
            SAMPLES as u64
        } else {
            (WARMUP + SAMPLES) as u64
        };
        allocs = allocs.saturating_add(after.saturating_sub(before) / claims);
        pooled.extend_from_slice(&samples);
        eprintln!(
            "run {run} {name} p50 {} p99 {}",
            percentile(&samples, 50),
            percentile(&samples, 99)
        );
    }
    let p50 = percentile(&pooled, 50);
    let p99 = percentile(&pooled, 99);
    let (lo, hi) = bootstrap_ci(&pooled, 50);
    eprintln!("arm {name}");
    eprintln!("samples {}", pooled.len());
    eprintln!("p50 {p50}");
    eprintln!("p99 {p99}");
    eprintln!("p50_ci95 {lo} {hi}");
    eprintln!("allocs_per_claim {}", allocs / RUNS as u64);
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn discard_cold_run(name: &str, kind: Arm) -> Result<(), i32> {
    let scratch = Scratch::create(&format!("{name}-cold"));
    let mut store = open_filled(scratch.path(), kind)?;
    let mut worker = OutboxWorker::with_defaults();
    let now = measure_now(kind);
    store
        .write_tx(|tx| {
            for _ in 0..WARMUP {
                let claimed = worker.claim_next(tx, now, true)?;
                black_box(claimed.as_ref().map(|(meta, _, _)| meta.seq_id()));
            }
            Ok(())
        })
        .map_err(|_| 2)?;
    eprintln!("discarded cold warmup {name}");
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn measure_now(kind: Arm) -> u64 {
    match kind {
        Arm::AllReady => ROWS + 1,
        Arm::Prefix | Arm::Due | Arm::LateDue => ROWS + 40_000,
        Arm::LateLease => ROWS + 30_000,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn open_filled(path: &Path, kind: Arm) -> Result<NativeStore, i32> {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).map_err(|_| 1)?;
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .map_err(|_| 1)?;
    store
        .write_tx(|tx| {
            let mut seq = 0;
            while seq < ROWS {
                tx.insert_outbox(&OutboxInsert {
                    target_kind: 1,
                    target_local: seq,
                    op_kind: 1,
                    payload: b"p",
                    now_ms: seq,
                })?;
                seq += 1;
            }
            Ok(())
        })
        .map_err(|_| 2)?;
    match kind {
        Arm::AllReady => {}
        Arm::Prefix => fill_prefix(&mut store)?,
        Arm::Due => fill_due(&mut store)?,
        Arm::LateDue => fill_late_due(&mut store)?,
        Arm::LateLease => fill_late_lease(&mut store)?,
    }
    Ok(store)
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_prefix(store: &mut NativeStore) -> Result<(), i32> {
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let mut seq = 1;
            while seq <= PREFIX {
                let claimed = worker.claim_next(tx, ROWS, true)?;
                let Some((meta, _, lease_gen)) = claimed else {
                    return Err(yomi_storage::StorageError::Constraint);
                };
                if meta.seq_id() != seq {
                    return Err(yomi_storage::StorageError::Constraint);
                }
                worker.record_failure(tx, seq, lease_gen, true, true, Some(1_000_000), ROWS, 0)?;
                seq += 1;
            }
            let mut leased = 0;
            while leased < EXPIRED {
                let Some((_, _, _)) = worker.claim_next(tx, ROWS, true)? else {
                    return Err(yomi_storage::StorageError::Constraint);
                };
                leased += 1;
            }
            Ok(())
        })
        .map_err(|_| 2)
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_due(store: &mut NativeStore) -> Result<(), i32> {
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let mut seq = 1;
            while seq <= ROWS {
                let claimed = worker.claim_next(tx, ROWS, true)?;
                let Some((meta, _, lease_gen)) = claimed else {
                    return Err(yomi_storage::StorageError::Constraint);
                };
                if meta.seq_id() != seq {
                    return Err(yomi_storage::StorageError::Constraint);
                }
                worker.record_failure(tx, seq, lease_gen, true, true, Some(1), ROWS, 0)?;
                seq += 1;
            }
            Ok(())
        })
        .map_err(|_| 2)
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_late_due(store: &mut NativeStore) -> Result<(), i32> {
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let mut seq = 1;
            while seq <= ROWS {
                let claimed = worker.claim_next(tx, ROWS, true)?;
                let Some((meta, _, lease_gen)) = claimed else {
                    return Err(yomi_storage::StorageError::Constraint);
                };
                if meta.seq_id() != seq {
                    return Err(yomi_storage::StorageError::Constraint);
                }
                let retry = if seq <= LATE { 1_000_000 } else { 1 };
                worker.record_failure(tx, seq, lease_gen, true, true, Some(retry), ROWS, 0)?;
                seq += 1;
            }
            Ok(())
        })
        .map_err(|_| 2)
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_late_lease(store: &mut NativeStore) -> Result<(), i32> {
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let mut seq = 0;
            while seq < ROWS {
                if worker.claim_next(tx, ROWS, true)?.is_none() {
                    return Err(yomi_storage::StorageError::Constraint);
                }
                seq += 1;
            }
            let mut leased = 0;
            while leased < LATE {
                if worker.claim_next(tx, ROWS + 30_000, true)?.is_none() {
                    return Err(yomi_storage::StorageError::Constraint);
                }
                leased += 1;
            }
            Ok(())
        })
        .map_err(|_| 2)
}

#[cfg(not(target_arch = "wasm32"))]
fn assert_late_shape(store: &NativeStore, kind: Arm, now: u64) -> Result<(), i32> {
    store
        .read_tx(|rx| {
            let mut due = 0;
            let mut expired = 0;
            let mut unexpired = 0;
            let mut seq = 1;
            while seq <= ROWS {
                let Some(state) = rx.outbox_state(seq)? else {
                    return Err(yomi_storage::StorageError::Corrupt);
                };
                if state.status == 0 && !state.claimable && state.next_retry_at_ms <= now {
                    due += 1;
                    if seq != ROWS {
                        return Err(yomi_storage::StorageError::Constraint);
                    }
                }
                if state.status == 1 && state.lease_until_ms <= now {
                    expired += 1;
                    if seq != ROWS {
                        return Err(yomi_storage::StorageError::Constraint);
                    }
                }
                if state.status == 1 && state.lease_until_ms > now {
                    unexpired += 1;
                }
                seq += 1;
            }
            match kind {
                Arm::LateDue if due == 1 => Ok(()),
                Arm::LateLease if expired == 1 && unexpired == LATE => Ok(()),
                _ => Err(yomi_storage::StorageError::Constraint),
            }
        })
        .map_err(|_| 4)
}

#[cfg(not(target_arch = "wasm32"))]
fn rearm_late(
    tx: &mut dyn yomi_storage::StorageTx,
    kind: Arm,
    now: u64,
    claimed: Option<(yomi_outbox::OutboxEntryMeta, Vec<u8>, u64)>,
) -> Result<(), yomi_storage::StorageError> {
    if !matches!(kind, Arm::LateDue | Arm::LateLease) {
        return Ok(());
    }
    let Some((meta, _, _)) = claimed else {
        return Err(yomi_storage::StorageError::Constraint);
    };
    if meta.seq_id() != ROWS {
        return Err(yomi_storage::StorageError::Constraint);
    }
    tx.rearm_outbox(ROWS, now, matches!(kind, Arm::LateLease))
}

#[cfg(not(target_arch = "wasm32"))]
fn count_expired(store: &NativeStore, now: u64) -> Result<u64, i32> {
    store
        .read_tx(|rx| {
            let mut seq = 1;
            let mut expired = 0;
            while seq <= ROWS {
                if rx
                    .outbox_state(seq)?
                    .is_some_and(|state| state.status == 1 && state.lease_until_ms <= now)
                {
                    expired += 1;
                }
                seq += 1;
            }
            Ok(expired)
        })
        .map_err(|_| 2)
}

#[cfg(not(target_arch = "wasm32"))]
fn percentile(samples: &[u64], pct: u64) -> u64 {
    let mut ordered = samples.to_vec();
    ordered.sort_unstable();
    let rank = (pct * ordered.len() as u64).div_ceil(100);
    let index = usize::try_from(rank.saturating_sub(1)).unwrap_or(0);
    ordered[usize::min(index, ordered.len() - 1)]
}

#[cfg(not(target_arch = "wasm32"))]
fn bootstrap_ci(samples: &[u64], pct: u64) -> (u64, u64) {
    let mut draws = [0u64; CI_DRAWS];
    let mut state = 0xF018_u64;
    for draw in &mut draws {
        let mut resample = Vec::with_capacity(samples.len());
        for _ in 0..samples.len() {
            state = state.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
            let index = usize::try_from(state % samples.len() as u64).unwrap_or(0);
            resample.push(samples[index]);
        }
        *draw = percentile(&resample, pct);
    }
    draws.sort_unstable();
    (draws[6], draws[249])
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)]
fn now_instant() -> std::time::Instant {
    std::time::Instant::now()
}

#[cfg(not(target_arch = "wasm32"))]
fn elapsed_ps(start: std::time::Instant) -> u64 {
    let nanos = now_instant().saturating_duration_since(start).as_nanos();
    u64::try_from(nanos.saturating_mul(1_000)).unwrap_or(u64::MAX)
}

#[cfg(not(target_arch = "wasm32"))]
fn commit_sha() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|text| text.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)]
fn cpu_name() -> String {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("model name"))
                .map(|line| line.split(':').nth(1).unwrap_or("").trim().to_string())
        })
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
struct Scratch {
    path: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl Scratch {
    #[allow(clippy::disallowed_methods)]
    fn create(tag: &str) -> Self {
        let mut path = std::env::temp_dir();
        path.push(format!("yomi-f018-claim-{tag}-{}", std::process::id()));
        remove_db(&path);
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Scratch {
    fn drop(&mut self) {
        remove_db(&self.path);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)]
fn remove_db(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(suffix(path, "-wal"));
    let _ = std::fs::remove_file(suffix(path, "-shm"));
    let _ = std::fs::remove_file(suffix(path, "-journal"));
}

#[cfg(not(target_arch = "wasm32"))]
fn suffix(path: &Path, tail: &str) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(tail.as_bytes());
    PathBuf::from(std::ffi::OsStr::from_bytes(&bytes))
}
