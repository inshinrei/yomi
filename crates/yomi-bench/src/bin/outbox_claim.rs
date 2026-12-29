#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

#[cfg(not(target_arch = "wasm32"))]
use std::hint::black_box;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use yomi_apple::NativeStore;
#[cfg(not(target_arch = "wasm32"))]
use yomi_outbox::OutboxWorker;
#[cfg(not(target_arch = "wasm32"))]
use yomi_storage::{ID_MIGRATIONS, OutboxInsert, SCHEMA_VERSION, StoragePort};

const ROWS: u64 = 12_000;
const PREFIX: u64 = 11_000;
const SAMPLES: usize = 100;
const WARMUP: usize = 8;

fn main() {
    std::process::exit(run());
}

#[cfg(target_arch = "wasm32")]
fn run() -> i32 {
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn run() -> i32 {
    match measure_arm("all-ready", false) {
        Ok(()) => {}
        Err(code) => return code,
    }
    match measure_arm("backed-off-prefix", true) {
        Ok(()) => {}
        Err(code) => return code,
    }
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn measure_arm(name: &str, delayed_prefix: bool) -> Result<(), i32> {
    let scratch = Scratch::create(name);
    let mut store = open_filled(scratch.path(), delayed_prefix)?;
    let mut worker = OutboxWorker::with_defaults();
    let now = ROWS + 40_000;
    let mut samples = [0u64; SAMPLES];
    store
        .write_tx(|tx| {
            for _ in 0..WARMUP {
                let claimed = worker.claim_next(tx, now, true)?;
                black_box(claimed.as_ref().map(|(meta, _)| meta.seq_id()));
            }
            for sample in &mut samples {
                let start = now_instant();
                let claimed = worker.claim_next(tx, now, true)?;
                *sample = elapsed_ps(start);
                black_box(claimed.as_ref().map(|(meta, _)| meta.seq_id()));
            }
            Ok(())
        })
        .map_err(|_| 2)?;
    let p50 = percentile(&samples, 50);
    let p99 = percentile(&samples, 99);
    eprintln!("arm {name}");
    eprint!("samples");
    for sample in samples {
        eprint!(" {sample}");
    }
    eprintln!();
    eprintln!("p50 {p50}");
    eprintln!("p99 {p99}");
    let _ = black_box(now);
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn open_filled(path: &Path, delayed_prefix: bool) -> Result<NativeStore, i32> {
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
    if delayed_prefix {
        let mut worker = OutboxWorker::with_defaults();
        store
            .write_tx(|tx| {
                let mut seq = 1;
                while seq <= PREFIX {
                    let claimed = worker.claim_next(tx, ROWS, true)?;
                    let Some((meta, _)) = claimed else {
                        return Err(yomi_storage::StorageError::Constraint);
                    };
                    if meta.seq_id() != seq {
                        return Err(yomi_storage::StorageError::Constraint);
                    }
                    worker.record_failure(tx, seq, true, true, Some(1_000_000), ROWS, 0)?;
                    seq += 1;
                }
                // Mix in expired leases among the remaining ready tail.
                let mut leased = 0;
                while leased < 200 {
                    let Some((meta, _)) = worker.claim_next(tx, 0, true)? else {
                        break;
                    };
                    let _ = meta;
                    leased += 1;
                }
                Ok(())
            })
            .map_err(|_| 2)?;
    }
    Ok(store)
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
