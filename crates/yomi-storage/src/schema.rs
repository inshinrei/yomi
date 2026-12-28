use alloc::string::String;

use crate::plan::Migration;

pub const SCHEMA_VERSION: u32 = 2;
pub const ID_TEXT_MAX_BYTES: usize = 1_048_576;

pub const ID_MAP_SQL: &str = "\
CREATE TABLE id_map (
    kind INTEGER NOT NULL CHECK (kind >= 0 AND kind <= 65535),
    local INTEGER NOT NULL,
    shape INTEGER NOT NULL CHECK (shape IN (1, 2, 3)),
    parent_kind INTEGER NOT NULL CHECK (parent_kind >= 0 AND parent_kind <= 65535),
    parent_local INTEGER NOT NULL,
    remote_int INTEGER NOT NULL,
    remote_text TEXT NOT NULL,
    PRIMARY KEY (kind, local),
    CHECK (
        (shape = 1 AND parent_kind = 0 AND parent_local = 0 AND remote_text = '')
        OR (shape = 2 AND parent_kind = 0 AND parent_local = 0 AND remote_int = 0
            AND length(CAST(remote_text AS BLOB)) <= 1048576)
        OR (shape = 3 AND remote_text = '')
    )
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX id_map_remote ON id_map (
    kind, shape, parent_kind, parent_local, remote_int, remote_text
);
";

pub const BLOB_META_SQL: &str = "\
CREATE TABLE blob_meta (
    id BLOB NOT NULL PRIMARY KEY CHECK (length(id) = 16),
    byte_len INTEGER NOT NULL CHECK (byte_len >= 0),
    class INTEGER NOT NULL CHECK (class >= 0 AND class <= 4),
    last_access_ms INTEGER NOT NULL CHECK (last_access_ms >= 0),
    pending INTEGER NOT NULL CHECK (pending IN (0, 1))
) STRICT, WITHOUT ROWID;
CREATE INDEX blob_meta_evict ON blob_meta (class DESC, last_access_ms ASC, id ASC);
";

pub static ID_MIGRATIONS: [Migration; 2] = [
    Migration {
        version: 1,
        sql: ID_MAP_SQL,
    },
    Migration {
        version: 2,
        sql: BLOB_META_SQL,
    },
];

pub const UPSERT_BLOB_SQL: &str = "\
INSERT INTO blob_meta (id, byte_len, class, last_access_ms, pending)
VALUES (?1, ?2, ?3, ?4, 0)
ON CONFLICT(id) DO UPDATE SET
    byte_len = excluded.byte_len,
    class = excluded.class,
    last_access_ms = excluded.last_access_ms,
    pending = 0";

pub const SELECT_BLOB_SQL: &str = "\
SELECT id, byte_len, class, last_access_ms
FROM blob_meta
WHERE id = ?1 AND pending = 0";

pub const TOUCH_BLOB_SQL: &str = "\
UPDATE blob_meta SET last_access_ms = ?2 WHERE id = ?1 AND pending = 0";

pub const MARK_BLOB_PENDING_SQL: &str = "\
UPDATE blob_meta SET pending = 1 WHERE id = ?1 AND pending = 0";

pub const CLEAR_BLOB_PENDING_SQL: &str = "\
UPDATE blob_meta SET pending = 0 WHERE id = ?1 AND pending = 1";

pub const DELETE_BLOB_SQL: &str = "DELETE FROM blob_meta WHERE id = ?1";

pub const PENDING_BLOB_SQL: &str = "SELECT id FROM blob_meta WHERE pending = 1";

pub const SCAN_BLOB_SQL: &str = "\
SELECT id, byte_len, class
FROM blob_meta
WHERE pending = 0
ORDER BY class DESC, last_access_ms ASC, id ASC";

pub const EVICT_BLOB_PLAN_SQL: &str = "\
EXPLAIN QUERY PLAN
SELECT id, byte_len, class
FROM blob_meta
WHERE pending = 0
ORDER BY class DESC, last_access_ms ASC, id ASC";

pub const SELECT_BY_LOCAL: &str = "\
SELECT shape, parent_kind, parent_local, remote_int, remote_text
FROM id_map
WHERE kind = ?1 AND local = ?2";

pub const SELECT_BY_REMOTE: &str = "\
SELECT local
FROM id_map
WHERE kind = ?1
    AND shape = ?2
    AND parent_kind = ?3
    AND parent_local = ?4
    AND remote_int = ?5
    AND remote_text = ?6";

pub const INSERT_ID_SQL: &str = "\
INSERT INTO id_map (
    kind, local, shape, parent_kind, parent_local, remote_int, remote_text
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";

pub const DELETE_ID_SQL: &str = "DELETE FROM id_map WHERE kind = ?1 AND local = ?2";

pub const BEGIN_IMMEDIATE: &str = "BEGIN IMMEDIATE";
pub const BEGIN_DEFERRED: &str = "BEGIN DEFERRED";
pub const USER_VERSION_PRAGMA: &str = "PRAGMA user_version";

pub fn pragma_assign(name: &str, value: u64) -> String {
    let mut sql = String::from("PRAGMA ");
    sql.push_str(name);
    sql.push_str(" = ");
    push_digits(&mut sql, value);
    sql
}

fn push_digits(out: &mut String, mut value: u64) {
    let mut digits = [0u8; 20];
    let mut index = digits.len();
    loop {
        index -= 1;
        digits[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    while index < digits.len() {
        out.push(char::from(digits[index]));
        index += 1;
    }
}
