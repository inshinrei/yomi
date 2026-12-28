use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use yomi_storage::{ID_MIGRATIONS, IdRow, RemoteShape, SCHEMA_VERSION, StorageError, StoragePort};

use super::store::NativeStore;

#[test]
fn open_store_holds_fcntl_locks() {
    let path = scratch("held");
    let store = migrated(&path);
    assert!(wal_locks_held(&path));
    #[cfg(target_os = "linux")]
    assert!(pid_locks(&path) > 0);
    drop(store);
}

#[test]
fn quiesce_drops_fcntl_locks_and_reopen_reads() {
    let path = scratch("zero");
    let mut store = migrated(&path);
    store.write_tx(|tx| tx.insert_id(&int_row(1, 11))).unwrap();
    assert!(wal_locks_held(&path));
    store.quiesce(1_000).unwrap();
    assert!(!any_locks_held(&path));
    #[cfg(target_os = "linux")]
    assert_eq!(pid_locks(&path), 0);
    assert_eq!(must_err(store.write_tx(|_| Ok(()))), StorageError::Closed);
    let store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    assert_eq!(
        store
            .read_tx(|rx| rx.id_by_local(1, 1))
            .unwrap()
            .map(|row| row.remote_int),
        Some(11)
    );
}

#[test]
#[allow(clippy::disallowed_methods)]
fn contended_quiesce_honors_zero_deadline() {
    use std::time::{Duration, Instant};

    let path = scratch("deadline");
    let mut store = migrated(&path);
    store.write_tx(|tx| tx.insert_id(&int_row(1, 1))).unwrap();
    let reader = rusqlite::Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    reader
        .query_row("SELECT count(*) FROM id_map", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    let started = Instant::now();
    assert_eq!(must_err(store.quiesce(0)), StorageError::BusyTimeout);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(must_err(store.write_tx(|_| Ok(()))), StorageError::Closed);
    drop(reader);
    assert!(!any_locks_held(&path));
    #[cfg(target_os = "linux")]
    assert_eq!(pid_locks(&path), 0);
}

#[test]
fn default_build_rejects_a_nonempty_key() {
    if cfg!(feature = "encryption-sqlite3mc") {
        return;
    }
    let path = scratch("key-off");
    let err = must_err(NativeStore::open_with_key(
        &path,
        SCHEMA_VERSION,
        Some(&[7u8; 32]),
    ));
    assert_eq!(err, StorageError::Io);
    assert!(absent(&path));
}

fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

fn int_row(local: u64, remote: i64) -> IdRow {
    IdRow {
        kind: 1,
        local,
        shape: RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: remote,
        remote_text: String::new(),
    }
}

fn must_err<T>(result: Result<T, StorageError>) -> StorageError {
    match result {
        Ok(_) => panic!("expected storage error"),
        Err(err) => err,
    }
}

pub(super) fn wal_locks_held(path: &Path) -> bool {
    let held = child_held_files(path);
    held.iter().any(|name| name == "db" || name == "shm")
}

pub(super) fn any_locks_held(path: &Path) -> bool {
    if !child_held_files(path).is_empty() {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        pid_locks(path) > 0
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn child_held_files(path: &Path) -> Vec<String> {
    let script = r#"
import fcntl, os, struct, sys

def pack():
    if sys.platform == "darwin":
        return struct.pack("qqihh", 0, 0, 0, fcntl.F_WRLCK, os.SEEK_SET)
    return struct.pack("hhqqi", fcntl.F_WRLCK, os.SEEK_SET, 0, 0, 0)

def unlock_type(blob):
    if sys.platform == "darwin":
        start, length, pid, kind, whence = struct.unpack("qqihh", blob)
        return kind
    kind, whence, start, length, pid = struct.unpack("hhqqi", blob)
    return kind

def probe(path):
    if not os.path.exists(path):
        return False
    fd = os.open(path, os.O_RDWR)
    try:
        queried = fcntl.fcntl(fd, fcntl.F_GETLK, pack())
        if unlock_type(queried) != fcntl.F_UNLCK:
            return True
        try:
            fcntl.fcntl(fd, fcntl.F_SETLK, pack())
        except OSError:
            return True
        unlock = pack()
        if sys.platform == "darwin":
            unlock = struct.pack("qqihh", 0, 0, 0, fcntl.F_UNLCK, os.SEEK_SET)
        else:
            unlock = struct.pack("hhqqi", fcntl.F_UNLCK, os.SEEK_SET, 0, 0, 0)
        fcntl.fcntl(fd, fcntl.F_SETLK, unlock)
        return False
    finally:
        os.close(fd)

base = sys.argv[1]
held = []
if probe(base):
    held.append("db")
if probe(base + "-wal"):
    held.append("wal")
if probe(base + "-shm"):
    held.append("shm")
print(",".join(held))
"#;
    let output = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim()
        .split(',')
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(target_os = "linux")]
#[allow(clippy::disallowed_methods)]
fn pid_locks(path: &Path) -> usize {
    let pid = std::process::id();
    let text = std::fs::read_to_string("/proc/locks").unwrap();
    let mut inodes = Vec::new();
    push_inode(&mut inodes, path);
    push_inode(&mut inodes, &suffix(path, "-wal"));
    push_inode(&mut inodes, &suffix(path, "-shm"));
    push_inode(&mut inodes, &suffix(path, "-journal"));
    let mut count = 0usize;
    for line in text.lines() {
        if lock_line_hits(line, pid, &inodes) {
            count += 1;
        }
    }
    count
}

#[cfg(target_os = "linux")]
#[allow(clippy::disallowed_methods)]
fn push_inode(out: &mut Vec<(u64, u64, u64)>, path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let dev = meta.dev();
    out.push((major(dev), minor(dev), meta.ino()));
}

#[cfg(target_os = "linux")]
fn major(dev: u64) -> u64 {
    (dev >> 8) & 0xfff
}

#[cfg(target_os = "linux")]
fn minor(dev: u64) -> u64 {
    (dev & 0xff) | ((dev >> 12) & 0xfff00)
}

#[cfg(target_os = "linux")]
fn lock_line_hits(line: &str, pid: u32, inodes: &[(u64, u64, u64)]) -> bool {
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 6 {
        return false;
    }
    let Ok(holder) = cols[4].parse::<u32>() else {
        return false;
    };
    if holder != pid {
        return false;
    }
    let mut parts = cols[5].split(':');
    let Some(maj) = parts
        .next()
        .and_then(|item| u64::from_str_radix(item, 16).ok())
    else {
        return false;
    };
    let Some(min) = parts
        .next()
        .and_then(|item| u64::from_str_radix(item, 16).ok())
    else {
        return false;
    };
    let Some(ino) = parts.next().and_then(|item| item.parse::<u64>().ok()) else {
        return false;
    };
    inodes.contains(&(maj, min, ino))
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f013-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(suffix(&path, "-wal"));
    let _ = std::fs::remove_file(suffix(&path, "-shm"));
    let _ = std::fs::remove_file(suffix(&path, "-journal"));
    path
}

fn suffix(path: &Path, tail: &str) -> PathBuf {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(tail.as_bytes());
    PathBuf::from(OsStr::from_bytes(&bytes))
}

#[allow(clippy::disallowed_methods)]
fn absent(path: &Path) -> bool {
    match std::fs::exists(path) {
        Ok(found) => !found,
        Err(_) => false,
    }
}
