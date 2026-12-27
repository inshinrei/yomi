use alloc::string::String;

use crate::plan::Migration;

pub const SCHEMA_VERSION: u32 = 1;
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

pub static ID_MIGRATIONS: [Migration; 1] = [Migration {
    version: 1,
    sql: ID_MAP_SQL,
}];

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
