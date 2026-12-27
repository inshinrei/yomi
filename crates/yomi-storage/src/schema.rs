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
