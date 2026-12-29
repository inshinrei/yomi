use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_bench::alloc::AllocTag;
use yomi_outbox::OutboxWorker;
use yomi_storage::{
    ID_MIGRATIONS, OutboxInsert, SCHEMA_VERSION, StorageError, StoragePort, StorageTx,
};

pub(crate) const ROWS: u64 = 12_000;
pub(crate) const PREFIX: u64 = 11_000;
pub(crate) const LATE: u64 = ROWS - 1;
pub(crate) const EXPIRED: u64 = 200;
pub(crate) const SAMPLES: usize = 256;
pub(crate) const WARMUP: usize = 16;
pub(crate) const RUNS: usize = 5;
const CI_DRAWS: usize = 256;
type RowSnap = (u8, bool, u64, u64, u64);

#[derive(Clone, Copy)]
pub(crate) enum Arm {
    AllReady,
    Prefix,
    Due,
    LateDue,
    LateLease,
}

pub(crate) fn measure_now(kind: Arm) -> u64 {
    match kind {
        Arm::AllReady => ROWS + 1,
        Arm::Prefix | Arm::Due | Arm::LateDue => ROWS + 40_000,
        Arm::LateLease => ROWS + 1,
    }
}

pub(crate) fn warm_now(kind: Arm) -> u64 {
    match kind {
        Arm::AllReady | Arm::Prefix => 0,
        Arm::Due | Arm::LateDue | Arm::LateLease => ROWS,
    }
}

pub(crate) fn alloc_count() -> u64 {
    AllocTag::Ours.count() + AllocTag::Storage.count()
}

pub(crate) fn time_claim(
    tx: &mut dyn StorageTx,
    worker: &mut OutboxWorker,
    now: u64,
    expect: Option<u64>,
) -> Result<(u64, u64), StorageError> {
    let before = alloc_count();
    let start = now_instant();
    let claimed = worker.claim_next(tx, now, true)?;
    let elapsed = elapsed_ps(start);
    let allocs = alloc_count().saturating_sub(before);
    let Some((meta, payload, _)) = claimed else {
        return Err(StorageError::Constraint);
    };
    std::hint::black_box(payload.len());
    if expect.is_some_and(|seq| meta.seq_id() != seq) {
        return Err(StorageError::Constraint);
    }
    Ok((elapsed, allocs))
}

pub(crate) fn warm_claims_nothing(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    now: u64,
) -> Result<(), i32> {
    store
        .write_tx(|tx| {
            let before = snapshot(tx)?;
            for _ in 0..WARMUP {
                if worker.claim_next(tx, now, true)?.is_some() {
                    return Err(StorageError::Constraint);
                }
            }
            if snapshot(tx)? != before {
                return Err(StorageError::Constraint);
            }
            Ok(())
        })
        .map_err(|_| 2)
}

pub(crate) fn snapshot_read(
    rx: &dyn yomi_storage::StoreRead,
) -> Result<Vec<RowSnap>, StorageError> {
    let mut rows = Vec::with_capacity(ROWS as usize);
    let mut seq = 1;
    while seq <= ROWS {
        let state = rx.outbox_state(seq)?.ok_or(StorageError::Corrupt)?;
        rows.push((
            state.status,
            state.claimable,
            state.lease_gen,
            state.next_retry_at_ms,
            state.lease_until_ms,
        ));
        seq += 1;
    }
    Ok(rows)
}

fn snapshot(tx: &mut dyn StorageTx) -> Result<Vec<RowSnap>, StorageError> {
    let mut rows = Vec::with_capacity(ROWS as usize);
    let mut seq = 1;
    while seq <= ROWS {
        let state = tx.outbox_state(seq)?.ok_or(StorageError::Corrupt)?;
        rows.push((
            state.status,
            state.claimable,
            state.lease_gen,
            state.next_retry_at_ms,
            state.lease_until_ms,
        ));
        seq += 1;
    }
    Ok(rows)
}

pub(crate) fn timed_rollback(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    warm: u64,
    now: u64,
    expect: u64,
) -> Result<(u64, u64), i32> {
    let mut sample = None;
    let rolled: Result<(), StorageError> = store.write_tx(|tx| {
        if worker.claim_next(tx, warm, true)?.is_some() {
            return Err(StorageError::Constraint);
        }
        sample = Some(time_claim(tx, worker, now, Some(expect))?);
        Err(StorageError::Constraint)
    });
    match (rolled, sample) {
        (Err(_), Some(sample)) => Ok(sample),
        _ => Err(2),
    }
}

pub(crate) fn open_filled(path: &Path, kind: Arm) -> Result<NativeStore, i32> {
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
        Arm::Due => fill_due(&mut store, false)?,
        Arm::LateDue => fill_due(&mut store, true)?,
        Arm::LateLease => fill_late_lease(&mut store)?,
    }
    Ok(store)
}

pub(crate) fn open_recovery(path: &Path) -> Result<NativeStore, i32> {
    let mut store = open_filled(path, Arm::Prefix)?;
    fill_prefix_tail(&mut store)?;
    Ok(store)
}

fn fill_prefix(store: &mut NativeStore) -> Result<(), i32> {
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let mut seq = 1;
            while seq <= PREFIX {
                let claimed = worker.claim_next(tx, ROWS, true)?;
                let Some((meta, _, lease_gen)) = claimed else {
                    return Err(StorageError::Constraint);
                };
                if meta.seq_id() != seq {
                    return Err(StorageError::Constraint);
                }
                worker.record_failure(tx, seq, lease_gen, true, true, Some(1_000_000), ROWS, 0)?;
                seq += 1;
            }
            let mut leased = 0;
            while leased < EXPIRED {
                if worker.claim_next(tx, ROWS, true)?.is_none() {
                    return Err(StorageError::Constraint);
                }
                leased += 1;
            }
            Ok(())
        })
        .map_err(|_| 2)
}

fn fill_prefix_tail(store: &mut NativeStore) -> Result<(), i32> {
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            while let Some((meta, _, lease_gen)) = worker.claim_next(tx, ROWS, true)? {
                worker.record_failure(
                    tx,
                    meta.seq_id(),
                    lease_gen,
                    true,
                    true,
                    Some(1_000_000),
                    ROWS,
                    0,
                )?;
            }
            Ok(())
        })
        .map_err(|_| 2)
}

fn fill_due(store: &mut NativeStore, late: bool) -> Result<(), i32> {
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let mut seq = 1;
            while seq <= ROWS {
                let claimed = worker.claim_next(tx, ROWS, true)?;
                let Some((meta, _, lease_gen)) = claimed else {
                    return Err(StorageError::Constraint);
                };
                if meta.seq_id() != seq {
                    return Err(StorageError::Constraint);
                }
                let retry = if late && seq <= LATE { 1_000_000 } else { 1 };
                worker.record_failure(tx, seq, lease_gen, true, true, Some(retry), ROWS, 0)?;
                seq += 1;
            }
            Ok(())
        })
        .map_err(|_| 2)
}

fn fill_late_lease(store: &mut NativeStore) -> Result<(), i32> {
    store
        .write_tx(|tx| {
            let mut leased = 0;
            while leased < LATE {
                if tx.claim_outbox(ROWS, 60_000)?.is_none() {
                    return Err(StorageError::Constraint);
                }
                leased += 1;
            }
            if tx.claim_outbox(ROWS, 1)?.is_none() {
                return Err(StorageError::Constraint);
            }
            Ok(())
        })
        .map_err(|_| 2)
}

pub(crate) fn assert_late_shape(store: &NativeStore, kind: Arm, now: u64) -> Result<(), i32> {
    store
        .read_tx(|rx| {
            let mut due = 0;
            let mut expired = 0;
            let mut unexpired = 0;
            let mut seq = 1;
            while seq <= ROWS {
                let Some(state) = rx.outbox_state(seq)? else {
                    return Err(StorageError::Corrupt);
                };
                if state.status == 0 && !state.claimable && state.next_retry_at_ms <= now {
                    due += 1;
                    if seq != ROWS {
                        return Err(StorageError::Constraint);
                    }
                }
                if state.status == 1 && state.lease_until_ms <= now {
                    expired += 1;
                    if seq != ROWS {
                        return Err(StorageError::Constraint);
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
                _ => Err(StorageError::Constraint),
            }
        })
        .map_err(|_| 4)
}

pub(crate) fn count_expired(store: &NativeStore, now: u64) -> Result<u64, i32> {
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

pub(crate) fn report(name: &str, samples: &[u64], allocs: u64) {
    let (lo, hi) = bootstrap_ci(samples, 50);
    eprintln!("arm {name}");
    eprintln!("samples {}", samples.len());
    eprintln!("p50 {}", percentile(samples, 50));
    eprintln!("p99 {}", percentile(samples, 99));
    eprintln!("p50_ci95 {lo} {hi}");
    eprintln!("allocs_per_claim {allocs}");
}

pub(crate) fn percentile(samples: &[u64], pct: u64) -> u64 {
    let mut ordered = samples.to_vec();
    ordered.sort_unstable();
    let rank = (pct * ordered.len() as u64).div_ceil(100);
    let index = usize::try_from(rank.saturating_sub(1)).unwrap_or(0);
    ordered[usize::min(index, ordered.len() - 1)]
}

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

#[allow(clippy::disallowed_methods)]
fn now_instant() -> std::time::Instant {
    std::time::Instant::now()
}

fn elapsed_ps(start: std::time::Instant) -> u64 {
    let nanos = now_instant().saturating_duration_since(start).as_nanos();
    u64::try_from(nanos.saturating_mul(1_000)).unwrap_or(u64::MAX)
}

pub(crate) fn commit_sha() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

#[allow(clippy::disallowed_methods)]
pub(crate) fn cpu_name() -> String {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("model name"))
                .map(|line| line.split(':').nth(1).unwrap_or("").trim().to_string())
        })
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

pub(crate) struct Scratch {
    pub(crate) path: PathBuf,
}

impl Scratch {
    #[allow(clippy::disallowed_methods)]
    pub(crate) fn create(tag: &str) -> Self {
        let mut path = std::env::temp_dir();
        path.push(format!("yomi-f018-claim-{tag}-{}", std::process::id()));
        remove_db(&path);
        Self { path }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        remove_db(&self.path);
    }
}

#[allow(clippy::disallowed_methods)]
fn remove_db(path: &Path) {
    for tail in ["", "-wal", "-shm", "-journal"] {
        let mut raw = path.as_os_str().to_os_string();
        raw.push(tail);
        let _ = std::fs::remove_file(PathBuf::from(raw));
    }
}
