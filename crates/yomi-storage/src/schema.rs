use alloc::string::String;

use crate::plan::Migration;

/// v6 keeps every v5 row. `seq_id` becomes AUTOINCREMENT so a completed
/// highest row cannot reuse its id. Markers live in `ack_marker`.
pub use crate::schema_ack::ACK_MARKER_SQL_V6;

pub const SCHEMA_VERSION: u32 = 10;
pub const ID_TEXT_MAX_BYTES: usize = 1_048_576;
/// Ack-marker bytes kept after `complete_ack`. Longer markers are `Constraint`.
pub const ACK_MARKER_MAX_BYTES: usize = 64;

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

pub const DOMAIN_OUTBOX_SQL: &str = concat!(
    "CREATE TABLE entity (\n",
    "    kind INTEGER NOT NULL CHECK (kind >= 0 AND kind <= 65535),\n",
    "    local INTEGER NOT NULL,\n",
    "    bytes BLOB NOT NULL,\n",
    "    PRIMARY KEY (kind, local)\n",
    ") STRICT, WITHOUT ROWID;\n",
    "CREATE TABLE outbox (\n",
    "    seq_id INTEGER PRIMARY KEY,\n",
    "    target_kind INTEGER NOT NULL CHECK (target_kind >= 0 AND target_kind <= 65535),\n",
    "    target_local INTEGER NOT NULL,\n",
    "    waiting_kind INTEGER CHECK (waiting_kind IS NULL OR (waiting_kind >= 0 AND waiting_kind <= 65535)),\n",
    "    waiting_local INTEGER,\n",
    "    op_kind INTEGER NOT NULL CHECK (op_kind >= 0 AND op_kind <= 65535),\n",
    "    payload BLOB NOT NULL CHECK (length(payload) <= 1024),\n",
    "    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),\n",
    "    lease_until_ms INTEGER NOT NULL CHECK (lease_until_ms >= 0),\n",
    "    next_retry_at_ms INTEGER NOT NULL CHECK (next_retry_at_ms >= 0),\n",
    "    attempts INTEGER NOT NULL CHECK (attempts >= 0 AND attempts <= 255),\n",
    "    status INTEGER NOT NULL CHECK (status IN (0, 1, 2, 3)),\n",
    "    CHECK (\n",
    "        (waiting_kind IS NULL AND waiting_local IS NULL)\n",
    "        OR (waiting_kind IS NOT NULL AND waiting_local IS NOT NULL)\n",
    "    )\n",
    ") STRICT;\n",
    "CREATE INDEX outbox_ready ON outbox (created_at_ms, seq_id, next_retry_at_ms) WHERE status = 0;\n",
    "CREATE INDEX outbox_waiting_remote ON outbox (waiting_kind, waiting_local, seq_id) WHERE status = 2;\n",
    "CREATE INDEX outbox_failed ON outbox (created_at_ms, seq_id) WHERE status = 3;\n",
);

/// v4 keeps every v3 row. `claimable` is the eligibility key: backed-off
/// Pending rows and unexpired Leased rows stay out of `outbox_claim`, so
/// `claim_next` SEARCH stays O(log N) behind a large delayed prefix.
/// `lease_gen` fences stale failure writes. `failed_at_ms` ages dead-letter.
pub const OUTBOX_CLAIM_SQL_V4: &str = concat!(
    "ALTER TABLE outbox ADD COLUMN claimable INTEGER NOT NULL DEFAULT 1 CHECK (claimable IN (0, 1));\n",
    "ALTER TABLE outbox ADD COLUMN lease_gen INTEGER NOT NULL DEFAULT 0 CHECK (lease_gen >= 0);\n",
    "ALTER TABLE outbox ADD COLUMN failed_at_ms INTEGER NOT NULL DEFAULT 0 CHECK (failed_at_ms >= 0);\n",
    "UPDATE outbox SET claimable = 0 WHERE status != 0;\n",
    "UPDATE outbox SET claimable = 0 WHERE status = 0 AND next_retry_at_ms > created_at_ms;\n",
    "UPDATE outbox SET failed_at_ms = created_at_ms WHERE status = 3;\n",
    "DROP INDEX outbox_ready;\n",
    "CREATE INDEX outbox_claim ON outbox (created_at_ms, seq_id) WHERE claimable = 1 AND status = 0;\n",
    "CREATE INDEX outbox_due_retry ON outbox (next_retry_at_ms, seq_id) WHERE status = 0 AND claimable = 0;\n",
    "CREATE INDEX outbox_ready_pending ON outbox (next_retry_at_ms, seq_id) WHERE status = 0 AND claimable = 1;\n",
    "CREATE INDEX outbox_due_lease ON outbox (lease_until_ms, seq_id) WHERE status = 1;\n",
    "CREATE INDEX outbox_failed_age ON outbox (failed_at_ms, seq_id) WHERE status = 3;\n",
    "CREATE TRIGGER outbox_claimable_insert BEFORE INSERT ON outbox\n",
    "WHEN NEW.claimable = 1 AND NEW.status != 0\n",
    "BEGIN SELECT RAISE(ABORT, 'outbox claimable'); END;\n",
    "CREATE TRIGGER outbox_claimable_update BEFORE UPDATE ON outbox\n",
    "WHEN NEW.claimable = 1 AND NEW.status != 0\n",
    "BEGIN SELECT RAISE(ABORT, 'outbox claimable'); END;\n",
);

/// v5 keeps every v4 row and persists collapse aliases so a dropped local
/// still resolves after restart or alias-ring eviction.
pub const ID_ALIAS_SQL_V5: &str = "\
CREATE TABLE id_alias (
    kind INTEGER NOT NULL CHECK (kind >= 0 AND kind <= 65535),
    dropped INTEGER NOT NULL,
    winner INTEGER NOT NULL,
    ord INTEGER NOT NULL,
    PRIMARY KEY (kind, dropped),
    CHECK (dropped != winner)
) STRICT, WITHOUT ROWID;
CREATE INDEX id_alias_winner ON id_alias (kind, winner);
CREATE INDEX id_alias_ord ON id_alias (ord);
CREATE TABLE id_high_water (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    high INTEGER NOT NULL CHECK (high >= 0),
    alias_ord INTEGER NOT NULL CHECK (alias_ord >= 0)
) STRICT;
INSERT INTO id_high_water (id, high, alias_ord) VALUES (1, 0, 0);
UPDATE id_high_water SET high = max(high, coalesce((SELECT max(local) FROM id_map), 0));
UPDATE id_high_water SET high = max(high, coalesce((SELECT max(parent_local) FROM id_map), 0));
UPDATE id_high_water SET high = max(high, coalesce((SELECT max(local) FROM entity), 0));
UPDATE id_high_water SET high = max(high, coalesce((SELECT max(target_local) FROM outbox), 0));
UPDATE id_high_water SET high = max(high, coalesce((SELECT max(waiting_local) FROM outbox), 0));
CREATE INDEX id_map_parent ON id_map (parent_kind, parent_local) WHERE shape = 3;
";

pub static ID_MIGRATIONS: [Migration; 10] = [
    Migration {
        version: 1,
        sql: ID_MAP_SQL,
    },
    Migration {
        version: 2,
        sql: BLOB_META_SQL,
    },
    Migration {
        version: 3,
        sql: DOMAIN_OUTBOX_SQL,
    },
    Migration {
        version: 4,
        sql: OUTBOX_CLAIM_SQL_V4,
    },
    Migration {
        version: 5,
        sql: ID_ALIAS_SQL_V5,
    },
    Migration {
        version: 6,
        sql: ACK_MARKER_SQL_V6,
    },
    Migration {
        version: 7,
        sql: crate::schema_poll::POLL_CURSOR_SQL_V7,
    },
    Migration {
        version: 8,
        sql: crate::schema_upload::UPLOAD_SQL_V8,
    },
    Migration {
        version: 9,
        sql: crate::schema_parent::ENTITY_PARENT_SQL_V9,
    },
    Migration {
        version: 10,
        sql: crate::schema_rank::ENTITY_RANK_SQL_V10,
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

pub const INSERT_ALIAS_SQL: &str = "\
INSERT INTO id_alias (kind, dropped, winner, ord) VALUES (?1, ?2, ?3, ?4)
ON CONFLICT(kind, dropped) DO UPDATE SET winner = excluded.winner";

pub const SELECT_ALIAS_SQL: &str = "\
SELECT winner FROM id_alias WHERE kind = ?1 AND dropped = ?2";

pub const RETARGET_ALIAS_SQL: &str = "\
UPDATE id_alias INDEXED BY id_alias_winner SET winner = ?3 WHERE kind = ?1 AND winner = ?2";

/// Alias rows kept after collapse. Eviction deletes unpinned excess by `ord`.
pub const ALIAS_RETENTION: u64 = 1_024;

pub const LIST_ALIAS_SQL: &str = "SELECT kind, dropped FROM id_alias ORDER BY ord ASC";

pub const ID_HIGH_WATER_SQL: &str = "SELECT high FROM id_high_water WHERE id = 1";

pub const NOTE_HIGH_WATER_SQL: &str = "\
UPDATE id_high_water SET high = max(high, ?1) WHERE id = 1";

pub const NEXT_ALIAS_ORD_SQL: &str = "\
UPDATE id_high_water SET alias_ord = alias_ord + 1 WHERE id = 1 RETURNING alias_ord";

pub const COUNT_ALIAS_SQL: &str = "SELECT count(*) FROM id_alias";

pub const PRUNE_ALIAS_SQL: &str = "DELETE FROM id_alias WHERE kind = ?1 AND dropped = ?2";

pub const SCOPED_CHILDREN_SQL: &str = "\
SELECT kind, local, remote_int FROM id_map
WHERE shape = 3 AND parent_kind = ?1 AND parent_local = ?2";

pub const REWRITE_WAITING_SQL: &str = "\
UPDATE outbox SET waiting_local = ?3
WHERE status = 2 AND waiting_kind = ?1 AND waiting_local = ?2";

/// Never-claimed rows may change `target_local`. Claimed rows keep reqId.
pub const REWRITE_ROW_TARGET_SQL: &str = "\
UPDATE outbox SET target_local = ?2
WHERE seq_id = ?1 AND lease_gen = 0 AND attempts = 0 AND status IN (0, 2)";

pub const LIVE_OUTBOX_SQL: &str = "\
SELECT seq_id, payload, target_kind, target_local, lease_gen, attempts, status
FROM outbox";

pub const PIN_OUTBOX_SQL: &str = "\
SELECT payload, target_kind, target_local, waiting_kind, waiting_local
FROM outbox WHERE status != 3";

pub const OUTBOX_PAYLOAD_SQL: &str = "SELECT payload FROM outbox";

pub const WRITE_PAYLOAD_SQL: &str = "UPDATE outbox SET payload = ?2 WHERE seq_id = ?1";

pub const UPSERT_ENTITY_SQL: &str = "\
INSERT INTO entity (kind, local, bytes) VALUES (?1, ?2, ?3)
ON CONFLICT(kind, local) DO UPDATE SET bytes = excluded.bytes";

pub const SELECT_ENTITY_SQL: &str = "SELECT bytes FROM entity WHERE kind = ?1 AND local = ?2";

pub const DELETE_ENTITY_SQL: &str = "DELETE FROM entity WHERE kind = ?1 AND local = ?2";

pub const INSERT_OUTBOX_SQL: &str = "\
INSERT INTO outbox (
    target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
    created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status, claimable,
    lease_gen, failed_at_ms
) VALUES (?1, ?2, NULL, NULL, ?3, ?4, ?5, 0, ?5, 0, 0, 1, 0, 0)";

pub const SELECT_OUTBOX_SQL: &str = "\
SELECT target_kind, target_local, op_kind, payload, created_at_ms, status
FROM outbox WHERE seq_id = ?1";

pub const COUNT_OUTBOX_SQL: &str = "SELECT count(*) FROM outbox";

pub const COUNT_ENTITY_SQL: &str = "SELECT count(*) FROM entity";

pub const OUTBOX_DEMOTE_SQL: &str = "\
UPDATE outbox SET claimable = 0
WHERE status = 0 AND claimable = 1 AND next_retry_at_ms > ?1";

pub const OUTBOX_PROMOTE_SQL: &str = "\
UPDATE outbox SET claimable = 1
WHERE status = 0 AND claimable = 0 AND next_retry_at_ms <= ?1";

pub const OUTBOX_RECOVER_SQL: &str = "\
UPDATE outbox SET
    status = 0,
    lease_until_ms = 0,
    claimable = CASE WHEN next_retry_at_ms <= ?1 THEN 1 ELSE 0 END
WHERE status = 1 AND lease_until_ms <= ?1";

pub const OUTBOX_CLAIM_SQL: &str = "\
SELECT seq_id, target_kind, target_local, waiting_kind, waiting_local,
    created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status, payload, lease_gen
FROM outbox
WHERE claimable = 1 AND status = 0 AND created_at_ms >= ?1 AND next_retry_at_ms <= ?2
    AND NOT EXISTS (
        SELECT 1 FROM upload_job
        WHERE parent_kind = outbox.parent_kind AND parent_local = outbox.parent_local
            AND outbox.seq_id > upload_job.after_seq
    )
ORDER BY created_at_ms ASC, seq_id ASC
LIMIT 1";

pub const OUTBOX_LEASE_SQL: &str = "\
UPDATE outbox SET status = 1, claimable = 0, lease_until_ms = ?2, lease_gen = lease_gen + 1
WHERE seq_id = ?1 AND claimable = 1 AND status = 0
RETURNING lease_gen";

pub const OUTBOX_STATE_SQL: &str = "\
SELECT target_kind, target_local, waiting_kind, waiting_local, created_at_ms,
    lease_until_ms, next_retry_at_ms, attempts, status, claimable, lease_gen, failed_at_ms
FROM outbox WHERE seq_id = ?1";

pub const OUTBOX_FAIL_SQL: &str = "\
UPDATE outbox SET
    status = ?2,
    attempts = ?3,
    next_retry_at_ms = ?4,
    claimable = ?5,
    lease_until_ms = 0,
    failed_at_ms = ?6
WHERE seq_id = ?1 AND status = 1 AND lease_gen = ?7";

pub const OUTBOX_PARK_SQL: &str = "\
UPDATE outbox SET
    status = 2,
    claimable = 0,
    lease_until_ms = 0,
    waiting_kind = ?2,
    waiting_local = ?3
WHERE seq_id = ?1 AND status = 1 AND lease_gen = ?4";

pub const OUTBOX_REQUEUE_SQL: &str = "\
UPDATE outbox SET
    status = 0,
    claimable = 1,
    lease_until_ms = 0,
    waiting_kind = NULL,
    waiting_local = NULL
WHERE seq_id = ?1 AND status = 1 AND lease_gen = ?2";

pub const OUTBOX_WAKE_SQL: &str = "\
UPDATE outbox SET
    status = 0,
    claimable = 1,
    lease_until_ms = 0,
    waiting_kind = NULL,
    waiting_local = NULL
WHERE status = 2 AND waiting_kind = ?1 AND waiting_local = ?2";

pub const OUTBOX_COMPLETE_SQL: &str = "\
DELETE FROM outbox WHERE seq_id = ?1 AND status = 1 AND lease_gen = ?2";

pub const SELECT_ACK_SQL: &str = "\
SELECT marker FROM ack_marker WHERE kind = ?1 AND local = ?2";

pub const UPSERT_ACK_SQL: &str = "\
INSERT INTO ack_marker (kind, local, marker, ord)
SELECT ?1, ?2, ?3, (SELECT coalesce(max(ord), 0) + 1 FROM ack_marker)
WHERE NOT EXISTS (SELECT 1 FROM id_map WHERE kind = ?1 AND local = ?2)
ON CONFLICT(kind, local) DO UPDATE SET marker = excluded.marker";

pub const OUTBOX_AGE_SQL: &str = "\
DELETE FROM outbox WHERE status = 3 AND failed_at_ms <= ?1";

pub const COUNT_FAILED_SQL: &str = "SELECT count(*) FROM outbox WHERE status = 3";

pub const OUTBOX_EVICT_SQL: &str = "\
DELETE FROM outbox WHERE seq_id IN (
    SELECT seq_id FROM outbox
    WHERE status = 3 AND failed_at_ms >= 0
    ORDER BY failed_at_ms ASC, seq_id ASC
    LIMIT ?1
)";

pub const OUTBOX_READY_SQL: &str = OUTBOX_CLAIM_SQL;

pub const OUTBOX_WAITING_SQL: &str = "\
SELECT seq_id FROM outbox
WHERE status = 2 AND waiting_kind = ?1 AND waiting_local = ?2
ORDER BY seq_id ASC";

pub const OUTBOX_FAILED_SQL: &str = "\
SELECT seq_id FROM outbox
WHERE status = 3 AND failed_at_ms < ?1
ORDER BY failed_at_ms ASC, seq_id ASC";

pub const OUTBOX_READY_PLAN_SQL: &str = "\
EXPLAIN QUERY PLAN
SELECT seq_id, target_kind, target_local, waiting_kind, waiting_local,
    created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status, payload, lease_gen
FROM outbox
WHERE claimable = 1 AND status = 0 AND created_at_ms >= ?1 AND next_retry_at_ms <= ?2
    AND NOT EXISTS (
        SELECT 1 FROM upload_job
        WHERE parent_kind = outbox.parent_kind AND parent_local = outbox.parent_local
            AND outbox.seq_id > upload_job.after_seq
    )
ORDER BY created_at_ms ASC, seq_id ASC
LIMIT 1";

pub const OUTBOX_WAITING_PLAN_SQL: &str = "\
EXPLAIN QUERY PLAN
SELECT seq_id FROM outbox
WHERE status = 2 AND waiting_kind = ?1 AND waiting_local = ?2
ORDER BY seq_id ASC";

pub const OUTBOX_FAILED_PLAN_SQL: &str = "\
EXPLAIN QUERY PLAN
SELECT seq_id FROM outbox
WHERE status = 3 AND failed_at_ms < ?1
ORDER BY failed_at_ms ASC, seq_id ASC";

pub const OUTBOX_DUE_RETRY_PLAN_SQL: &str = "\
EXPLAIN QUERY PLAN
SELECT seq_id FROM outbox
WHERE status = 0 AND claimable = 0 AND next_retry_at_ms <= ?1
LIMIT 1";

pub const OUTBOX_DUE_LEASE_PLAN_SQL: &str = "\
EXPLAIN QUERY PLAN
SELECT seq_id FROM outbox
WHERE status = 1 AND lease_until_ms <= ?1
LIMIT 1";

pub const OUTBOX_DEMOTE_PLAN_SQL: &str = "\
EXPLAIN QUERY PLAN
SELECT seq_id FROM outbox
WHERE status = 0 AND claimable = 1 AND next_retry_at_ms > ?1";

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
