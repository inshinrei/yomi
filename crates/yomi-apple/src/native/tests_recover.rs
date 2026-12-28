use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use yomi_storage::{ID_MIGRATIONS, IdRow, RemoteShape, SCHEMA_VERSION, StorageError, StoragePort};

use super::store::NativeStore;

const JOURNAL_MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];

#[test]
fn schema_too_new_hot_wal_leaves_every_file() {
    let path = scratch("hot-wal-src");
    let conn = Connection::open(&path).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    conn.execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1))
        .unwrap();
    conn.execute_batch("COMMIT").unwrap();
    let frozen = scratch("hot-wal");
    copy_file(&path, &frozen);
    copy_file(&suffix(&path, "-wal"), &suffix(&frozen, "-wal"));
    copy_file(&suffix(&path, "-shm"), &suffix(&frozen, "-shm"));
    drop(conn);

    let main = read_file(&frozen);
    let wal = read_file(&suffix(&frozen, "-wal"));
    let shm = read_file(&suffix(&frozen, "-shm"));
    assert_eq!(header_version(&main), 0);
    assert_eq!(
        must_err(NativeStore::open(&frozen, SCHEMA_VERSION)),
        StorageError::SchemaTooNew {
            disk: SCHEMA_VERSION + 1,
            supported: SCHEMA_VERSION
        }
    );
    assert_eq!(read_file(&frozen), main);
    assert_eq!(read_file(&suffix(&frozen, "-wal")), wal);
    assert_eq!(read_file(&suffix(&frozen, "-shm")), shm);

    remove_file(&suffix(&frozen, "-shm"));
    assert_eq!(
        must_err(NativeStore::open(&frozen, SCHEMA_VERSION)),
        StorageError::SchemaTooNew {
            disk: SCHEMA_VERSION + 1,
            supported: SCHEMA_VERSION
        }
    );
    assert!(absent(&suffix(&frozen, "-shm")));
    assert_eq!(read_file(&frozen), main);
    assert_eq!(read_file(&suffix(&frozen, "-wal")), wal);
}

#[test]
fn hot_journal_too_new_leaves_the_files() {
    let frozen = hot_journal("journal-new", (SCHEMA_VERSION + 1) as i32, 0);
    let main = read_file(&frozen);
    let journal = read_file(&suffix(&frozen, "-journal"));
    assert_eq!(header_version(&main), 0);
    assert!(
        journal.starts_with(&JOURNAL_MAGIC),
        "len {} head {:02x?}",
        journal.len(),
        &journal[..journal.len().min(32)]
    );
    assert_eq!(
        must_err(NativeStore::open(&frozen, SCHEMA_VERSION)),
        StorageError::SchemaTooNew {
            disk: SCHEMA_VERSION + 1,
            supported: SCHEMA_VERSION
        }
    );
    assert_eq!(read_file(&frozen), main);
    assert_eq!(read_file(&suffix(&frozen, "-journal")), journal);
    assert!(absent(&suffix(&frozen, "-wal")));
    assert!(absent(&suffix(&frozen, "-shm")));
}

#[test]
fn hot_journal_rolls_back_to_the_committed_version() {
    let frozen = hot_journal("journal-old", 0, 2);
    let journal = read_file(&suffix(&frozen, "-journal"));
    assert_eq!(header_version(&read_file(&frozen)), 2);
    assert!(
        journal.starts_with(&JOURNAL_MAGIC),
        "len {} head {:02x?}",
        journal.len(),
        &journal[..journal.len().min(32)]
    );
    let store = NativeStore::open(&frozen, SCHEMA_VERSION).unwrap();
    assert_eq!(
        store
            .connection()
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn aborted_writer_keeps_the_committed_rows() {
    let path = scratch("abort-src");
    let mut store = migrated(&path);
    store
        .write_tx(|tx| {
            let mut local = 1u64;
            while local <= 2000 {
                tx.insert_id(&int_row(local))?;
                local += 1;
            }
            Ok(())
        })
        .unwrap();
    let wal = suffix(&path, "-wal");
    let before = file_len(&wal);
    store
        .connection()
        .unwrap()
        .execute_batch("PRAGMA cache_size = 1")
        .unwrap();
    let frozen = scratch("abort");
    let err = must_err(store.write_tx(|tx| -> Result<(), StorageError> {
        let mut local = 3000u64;
        while local < 3064 {
            tx.insert_id(&int_row(local))?;
            local += 1;
        }
        assert!(file_len(&wal) > before);
        copy_file(&path, &frozen);
        copy_file(&wal, &suffix(&frozen, "-wal"));
        Err(StorageError::Io)
    }));
    assert_eq!(err, StorageError::Io);
    drop(store);

    let store = NativeStore::open(&frozen, SCHEMA_VERSION).unwrap();
    {
        let conn = store.connection().unwrap();
        let count: i64 = conn
            .query_row("SELECT count(*) FROM id_map", [], |row| row.get(0))
            .unwrap();
        let status: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2000);
        assert_eq!(status, "ok");
    }
    assert!(store.read_tx(|rx| rx.id_by_local(1, 1)).unwrap().is_some());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(1, 2000))
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(1, 3000))
            .unwrap()
            .is_none()
    );
}

#[test]
fn garbage_stays_corrupt() {
    let path = scratch("garbage");
    write_file(&path, b"not a database");
    let before = read_file(&path);
    assert_eq!(
        must_err(NativeStore::open(&path, SCHEMA_VERSION)),
        StorageError::Corrupt
    );
    assert_eq!(read_file(&path), before);
    assert!(absent(&suffix(&path, "-wal")));
    assert!(absent(&suffix(&path, "-shm")));
    assert!(absent(&suffix(&path, "-journal")));
}

#[test]
fn negative_user_version_is_corrupt() {
    let path = scratch("negative");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA user_version = -1").unwrap();
    conn.close().unwrap();
    let before = read_file(&path);
    assert_eq!(
        must_err(NativeStore::open(&path, SCHEMA_VERSION)),
        StorageError::Corrupt
    );
    assert_eq!(read_file(&path), before);
}

#[test]
fn empty_file_stays_empty() {
    let path = scratch("empty");
    write_file(&path, b"");
    assert_eq!(
        must_err(NativeStore::open(&path, SCHEMA_VERSION)),
        StorageError::Io
    );
    assert_eq!(read_file(&path), b"");
    assert!(absent(&suffix(&path, "-wal")));
    assert!(absent(&suffix(&path, "-shm")));
}

#[test]
fn directory_is_io() {
    let path = scratch("directory");
    remove_dir(&path);
    create_dir(&path);
    assert_eq!(
        must_err(NativeStore::open(&path, SCHEMA_VERSION)),
        StorageError::Io
    );
}

fn hot_journal(name: &str, committed: i32, dirty: i32) -> PathBuf {
    let path = scratch(&format!("{name}-src"));
    let conn = Connection::open(&path).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    conn.execute_batch(&format!("PRAGMA user_version = {committed}"))
        .unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    conn.execute_batch("CREATE TABLE dirty (id INTEGER);")
        .unwrap();
    let frozen = scratch(name);
    let journal = suffix(&frozen, "-journal");
    copy_file(&path, &frozen);
    copy_file(&suffix(&path, "-journal"), &journal);
    drop(conn);
    seal_hot_journal(&journal);
    poke_user_version(&frozen, dirty);
    frozen
}

#[allow(clippy::disallowed_methods, clippy::disallowed_types)]
fn seal_hot_journal(path: &Path) {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.write_all(&JOURNAL_MAGIC).unwrap();
    file.seek(SeekFrom::Start(8)).unwrap();
    file.write_all(&(-1i32).to_be_bytes()).unwrap();
}

#[allow(clippy::disallowed_methods, clippy::disallowed_types)]
fn poke_user_version(path: &Path, version: i32) {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(60)).unwrap();
    file.write_all(&version.to_be_bytes()).unwrap();
}

fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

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

fn header_version(header: &[u8]) -> i32 {
    i32::from_be_bytes([header[60], header[61], header[62], header[63]])
}

fn must_err<T>(result: Result<T, StorageError>) -> StorageError {
    match result {
        Ok(_) => panic!("expected storage error"),
        Err(err) => err,
    }
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f011-{name}-{}", std::process::id()));
    remove_file(&path);
    remove_file(&suffix(&path, "-wal"));
    remove_file(&suffix(&path, "-shm"));
    remove_file(&suffix(&path, "-journal"));
    path
}

fn suffix(path: &Path, tail: &str) -> PathBuf {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(tail.as_bytes());
    PathBuf::from(OsStr::from_bytes(&bytes))
}

#[allow(clippy::disallowed_methods)]
fn read_file(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

#[allow(clippy::disallowed_methods)]
fn write_file(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
}

#[allow(clippy::disallowed_methods)]
fn copy_file(from: &Path, to: &Path) {
    std::fs::copy(from, to).unwrap();
}

#[allow(clippy::disallowed_methods)]
fn remove_file(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[allow(clippy::disallowed_methods)]
fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

#[allow(clippy::disallowed_methods)]
fn absent(path: &Path) -> bool {
    match std::fs::exists(path) {
        Ok(found) => !found,
        Err(_) => false,
    }
}

#[allow(clippy::disallowed_methods)]
fn create_dir(path: &Path) {
    std::fs::create_dir(path).unwrap();
}

#[allow(clippy::disallowed_methods)]
fn remove_dir(path: &Path) {
    match std::fs::remove_dir(path) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => panic!("{err}"),
    }
}
