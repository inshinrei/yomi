use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use yomi_storage::{ID_MIGRATIONS, Migration, SCHEMA_VERSION, StorageError, StoragePort};

use super::store::NativeStore;

const ABC: [u8; 32] = [
    0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
    0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
];

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

#[test]
fn sha256_abc() {
    assert_eq!(sha256(b"abc"), ABC);
}

#[test]
fn schema_too_new_keeps_the_delete_mode_hash() {
    let path = scratch("delete-mode");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1))
        .unwrap();
    conn.close().unwrap();
    let before = file_hash(&path);
    let err = must_err(NativeStore::open(&path, SCHEMA_VERSION));
    assert_eq!(
        err,
        StorageError::SchemaTooNew {
            disk: SCHEMA_VERSION + 1,
            supported: SCHEMA_VERSION
        }
    );
    assert_eq!(file_hash(&path), before);
    assert!(absent(&suffix(&path, "-wal")));
    assert!(absent(&suffix(&path, "-shm")));
}

#[test]
fn schema_too_new_keeps_the_checkpointed_wal_hash() {
    let path = scratch("wal-mode");
    let conn = Connection::open(&path).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        let _: i64 = row.get(0)?;
        Ok(())
    })
    .unwrap();
    conn.execute_batch(&format!("PRAGMA user_version = {}", SCHEMA_VERSION + 1))
        .unwrap();
    conn.close().unwrap();
    let before = file_hash(&path);
    let err = must_err(NativeStore::open(&path, SCHEMA_VERSION));
    assert_eq!(
        err,
        StorageError::SchemaTooNew {
            disk: SCHEMA_VERSION + 1,
            supported: SCHEMA_VERSION
        }
    );
    assert_eq!(file_hash(&path), before);
}

#[test]
fn native_pragmas_match() {
    let path = scratch("pragmas");
    let store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    let conn = store.connection().unwrap();
    assert_eq!(pragma_i64(conn, "busy_timeout"), 5000);
    assert_eq!(pragma_i64(conn, "foreign_keys"), 1);
    assert_eq!(pragma_i64(conn, "synchronous"), 1);
    assert_eq!(pragma_i64(conn, "cache_size"), -4000);
    assert_eq!(pragma_text(conn, "journal_mode"), "wal");
    assert_eq!(pragma_i64(conn, "page_size"), 4096);
    assert_eq!(pragma_i64(conn, "wal_autocheckpoint"), 1000);
    // sqlite3mc-src 208.0.0 wraps SQLite 3.54.1. crates.io has no 3.55.0 build.
    let version = if cfg!(feature = "encryption-sqlite3mc") {
        "3.54.1"
    } else {
        "3.55.0"
    };
    assert_eq!(store.sqlite_version().unwrap(), version);
}

#[test]
fn migrations_are_forward_and_idempotent() {
    let path = scratch("migrate");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    let conn = store.connection().unwrap();
    assert_eq!(pragma_i64(conn, "user_version"), i64::from(SCHEMA_VERSION));
    assert_eq!(count_named(conn, "id_map"), 1);
    assert_eq!(count_named(conn, "blob_meta"), 1);
    assert_eq!(count_named(conn, "entity"), 1);
    assert_eq!(count_named(conn, "outbox"), 1);
    assert_eq!(count_named(conn, "outbox_ready"), 0);
    assert_eq!(count_named(conn, "outbox_claim"), 1);
    assert_eq!(count_named(conn, "outbox_due_retry"), 1);
    assert_eq!(count_named(conn, "outbox_unready"), 1);
    assert_eq!(count_named(conn, "outbox_due_lease"), 1);
    assert_eq!(count_named(conn, "outbox_leased_order"), 1);
    assert_eq!(count_named(conn, "outbox_waiting_remote"), 1);
    assert_eq!(count_named(conn, "outbox_failed"), 1);
    assert_eq!(count_named(conn, "outbox_failed_age"), 1);
}

#[test]
fn failed_step_does_not_bump_user_version() {
    let path = scratch("migrate-fail");
    let mut store = NativeStore::open(&path, 1).unwrap();
    let steps = [Migration {
        version: 1,
        sql: "CREATE TABLE boom (id INTEGER); SELECT * FROM missing_table;",
    }];
    let err = must_err(store.run_migrations(1, &steps));
    assert_eq!(err, StorageError::Io);
    let conn = store.connection().unwrap();
    assert_eq!(pragma_i64(conn, "user_version"), 0);
    assert_eq!(count_named(conn, "boom"), 0);
}

#[test]
fn duplicate_key_step_is_a_constraint() {
    let path = scratch("migrate-constraint");
    let mut store = NativeStore::open(&path, 1).unwrap();
    let steps = [Migration {
        version: 1,
        sql: "\
CREATE TABLE t(id INTEGER PRIMARY KEY);
INSERT INTO t(id) VALUES (1);
INSERT INTO t(id) VALUES (1);",
    }];
    assert_eq!(
        must_err(store.run_migrations(1, &steps)),
        StorageError::Constraint
    );
    let conn = store.connection().unwrap();
    assert_eq!(pragma_i64(conn, "user_version"), 0);
    assert_eq!(count_named(conn, "t"), 0);
}

#[test]
#[allow(clippy::disallowed_methods)]
fn locked_migration_returns_busy_timeout() {
    use std::time::{Duration, Instant};

    let path = scratch("migrate-busy");
    let mut store = NativeStore::open(&path, 1).unwrap();
    let other = Connection::open(&path).unwrap();
    other.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let steps = [Migration {
        version: 1,
        sql: "CREATE TABLE t(id INTEGER);",
    }];
    let started = Instant::now();
    let err = must_err(store.run_migrations(1, &steps));
    assert_eq!(err, StorageError::BusyTimeout);
    assert!(started.elapsed() >= Duration::from_secs(4));
    drop(other);
    assert_eq!(pragma_i64(store.connection().unwrap(), "user_version"), 0);
}

#[test]
fn checkpoint_busy_still_closes() {
    let path = scratch("checkpoint-busy");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO id_map (
                kind, local, shape, parent_kind, parent_local, remote_int, remote_text
            ) VALUES (1, 1, 1, 0, 0, 1, '')",
            [],
        )
        .unwrap();
    let reader = Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    reader
        .query_row("SELECT count(*) FROM id_map", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(must_err(store.quiesce(0)), StorageError::BusyTimeout);
    assert_eq!(must_err(store.write_tx(|_| Ok(()))), StorageError::Closed);
    drop(reader);
}

#[test]
fn quiesce_releases_the_connection() {
    let path = scratch("quiesce");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store.quiesce(0).unwrap();
    assert_eq!(must_err(store.write_tx(|_| Ok(()))), StorageError::Closed);
    assert_eq!(must_err(store.read_tx(|_| Ok(()))), StorageError::Closed);
    assert_eq!(
        must_err(store.run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)),
        StorageError::Closed
    );
    store.quiesce(1).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA busy_timeout = 0").unwrap();
    conn.execute_batch("BEGIN EXCLUSIVE").unwrap();
    conn.execute_batch("ROLLBACK").unwrap();
}

#[test]
fn empty_memory_and_oversized_current_are_io() {
    let path = scratch("oversized");
    assert_eq!(
        must_err(NativeStore::open(Path::new(""), 1)),
        StorageError::Io
    );
    assert_eq!(
        must_err(NativeStore::open(Path::new(":memory:"), 1)),
        StorageError::Io
    );
    assert_eq!(
        must_err(NativeStore::open(&path, 2_147_483_648)),
        StorageError::Io
    );
    assert!(absent(&path));
}

fn must_err<T>(result: Result<T, StorageError>) -> StorageError {
    match result {
        Ok(_) => panic!("expected storage error"),
        Err(err) => err,
    }
}

fn pragma_i64(conn: &Connection, name: &str) -> i64 {
    let sql = format!("PRAGMA {name}");
    conn.query_row(&sql, [], |row| row.get(0)).unwrap()
}

fn pragma_text(conn: &Connection, name: &str) -> String {
    let sql = format!("PRAGMA {name}");
    conn.query_row(&sql, [], |row| row.get(0)).unwrap()
}

fn count_named(conn: &Connection, name: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE name = ?1",
        [name],
        |row| row.get(0),
    )
    .unwrap()
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f011-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(suffix(&path, "-wal"));
    let _ = std::fs::remove_file(suffix(&path, "-shm"));
    let _ = std::fs::remove_file(suffix(&path, "-journal"));
    path
}

#[allow(clippy::disallowed_methods)]
fn absent(path: &Path) -> bool {
    match std::fs::exists(path) {
        Ok(found) => !found,
        Err(_) => false,
    }
}

#[allow(clippy::disallowed_methods)]
fn file_hash(path: &Path) -> [u8; 32] {
    sha256(&std::fs::read(path).unwrap())
}

fn suffix(path: &Path, tail: &str) -> PathBuf {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(tail.as_bytes());
    PathBuf::from(OsStr::from_bytes(&bytes))
}

fn sha256(message: &[u8]) -> [u8; 32] {
    let mut state = [
        0x6a09e667u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut block = [0u8; 64];
    let mut filled = 0usize;
    let bits = (message.len() as u64).saturating_mul(8);
    for &byte in message {
        block[filled] = byte;
        filled += 1;
        if filled == 64 {
            compress(&mut state, &block);
            filled = 0;
        }
    }
    block[filled] = 0x80;
    filled += 1;
    if filled > 56 {
        while filled < 64 {
            block[filled] = 0;
            filled += 1;
        }
        compress(&mut state, &block);
        filled = 0;
        block = [0u8; 64];
    }
    while filled < 56 {
        block[filled] = 0;
        filled += 1;
    }
    block[56..64].copy_from_slice(&bits.to_be_bytes());
    compress(&mut state, &block);
    let mut out = [0u8; 32];
    for (index, word) in state.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut words = [0u32; 64];
    let mut index = 0;
    while index < 16 {
        let offset = index * 4;
        words[index] = u32::from_be_bytes([
            block[offset],
            block[offset + 1],
            block[offset + 2],
            block[offset + 3],
        ]);
        index += 1;
    }
    while index < 64 {
        let s0 = words[index - 15].rotate_right(7)
            ^ words[index - 15].rotate_right(18)
            ^ (words[index - 15] >> 3);
        let s1 = words[index - 2].rotate_right(17)
            ^ words[index - 2].rotate_right(19)
            ^ (words[index - 2] >> 10);
        words[index] = words[index - 16]
            .wrapping_add(s0)
            .wrapping_add(words[index - 7])
            .wrapping_add(s1);
        index += 1;
    }
    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];
    let mut round = 0;
    while round < 64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = (e & f) ^ (!e & g);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(choose)
            .wrapping_add(K[round])
            .wrapping_add(words[round]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
        round += 1;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}
