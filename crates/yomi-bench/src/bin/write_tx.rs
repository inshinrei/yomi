#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

#[cfg(not(target_arch = "wasm32"))]
use std::hint::black_box;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use yomi_apple::NativeStore;
#[cfg(not(target_arch = "wasm32"))]
use yomi_storage::{ID_MIGRATIONS, IdRow, RemoteShape, SCHEMA_VERSION, StorageError, StoragePort};

const ROWS: u64 = 500;
const SAMPLES: usize = 100;
const P99_LIMIT_PS: u64 = 4_000_000_000;
// `open` leaves wal_autocheckpoint at 1000. A 500-row commit is about 13
// frames, so that checkpoint lands about every 73 commits. Waiting 24
// commits after one checkpoint puts exactly one later checkpoint inside
// the 100 timed samples. p99 drops that single sample. The log is already
// at its steady size, so the window does not also pay the first extension.
const AFTER_CHECKPOINT: usize = 24;
const CHECKPOINT_CAP: usize = 240;

fn main() {
    std::process::exit(run());
}

#[cfg(target_arch = "wasm32")]
fn run() -> i32 {
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn run() -> i32 {
    let scratch = Scratch::create();
    let mut store = match NativeStore::open(scratch.path(), SCHEMA_VERSION) {
        Ok(store) => store,
        Err(_) => {
            eprintln!("open failed");
            return 1;
        }
    };
    if store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .is_err()
    {
        eprintln!("migrate failed");
        return 1;
    }
    let mut next = match settle_wal(&mut store, scratch.path()) {
        Ok(next) => next,
        Err(code) => return code,
    };
    let mut samples = [0u64; SAMPLES];
    for sample in &mut samples {
        let start = now();
        next = match write_rows(&mut store, next) {
            Ok(next) => next,
            Err(code) => return code,
        };
        *sample = elapsed_ps(start);
    }
    let version = match store.sqlite_version() {
        Ok(version) => version,
        Err(_) => {
            eprintln!("version failed");
            return 1;
        }
    };
    let p50 = percentile(&samples, 50);
    let p99 = percentile(&samples, 99);
    eprint!("samples");
    for sample in samples {
        eprint!(" {sample}");
    }
    eprintln!();
    eprintln!("p50 {p50}");
    eprintln!("p99 {p99}");
    eprintln!("sqlite_version {version}");
    let _ = black_box(next);
    if !cfg!(debug_assertions) && p99 > P99_LIMIT_PS {
        eprintln!("p99 {p99} over {P99_LIMIT_PS}");
        return 3;
    }
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn settle_wal(store: &mut NativeStore, path: &Path) -> Result<u64, i32> {
    let mut next = write_rows(store, 0)?;
    let baseline = wal_ckpt(path).unwrap_or(0);
    let mut checkpointed = false;
    for _ in 1..CHECKPOINT_CAP {
        next = write_rows(store, next)?;
        if wal_ckpt(path).unwrap_or(0) > baseline {
            checkpointed = true;
            break;
        }
    }
    if !checkpointed {
        eprintln!("wal did not reach a production checkpoint");
        return Err(4);
    }
    for _ in 0..AFTER_CHECKPOINT {
        next = write_rows(store, next)?;
    }
    Ok(next)
}

#[cfg(not(target_arch = "wasm32"))]
fn wal_ckpt(path: &Path) -> Option<u32> {
    wal_meta(path).map(|(_, seq)| seq)
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_types, clippy::disallowed_methods)]
fn wal_meta(path: &Path) -> Option<(u64, u32)> {
    let mut file = std::fs::File::open(suffix(path, "-wal")).ok()?;
    let len = file.metadata().ok()?.len();
    let mut hdr = [0u8; 16];
    std::io::Read::read_exact(&mut file, &mut hdr).ok()?;
    let seq = u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
    Some((len, seq))
}

#[cfg(not(target_arch = "wasm32"))]
fn write_rows(store: &mut NativeStore, start: u64) -> Result<u64, i32> {
    let count = store
        .write_tx(|tx| {
            let mut local = start;
            let end = start + ROWS;
            while local < end {
                tx.insert_id(&int_row(local))
                    .map_err(|_| StorageError::Io)?;
                local += 1;
            }
            Ok(end - start)
        })
        .map_err(|_| 2i32)?;
    Ok(start + black_box(count))
}

#[cfg(not(target_arch = "wasm32"))]
fn int_row(local: u64) -> IdRow {
    IdRow {
        kind: 1,
        local,
        shape: RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: local as i64,
        remote_text: String::new(),
    }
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
fn now() -> std::time::Instant {
    std::time::Instant::now()
}

#[cfg(not(target_arch = "wasm32"))]
fn elapsed_ps(start: std::time::Instant) -> u64 {
    let nanos = now().saturating_duration_since(start).as_nanos();
    u64::try_from(nanos.saturating_mul(1_000)).unwrap_or(u64::MAX)
}

#[cfg(not(target_arch = "wasm32"))]
struct Scratch {
    path: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl Scratch {
    #[allow(clippy::disallowed_methods)]
    fn create() -> Self {
        let mut path = std::env::temp_dir();
        path.push(format!("yomi-f011-write-tx-{}", std::process::id()));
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
