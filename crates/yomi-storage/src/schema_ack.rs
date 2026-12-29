/// One statement: lease fields, one-hop alias, chain flag, remote and marker presence.
pub const LEASE_ACK_SQL: &str = "\
SELECT o.status, o.lease_gen, o.op_kind, o.target_local,
    CASE WHEN a.winner IS NULL THEN NULL ELSE (
        SELECT winner FROM id_alias WHERE kind = o.target_kind AND dropped = a.winner
    ) END,
    EXISTS(
        SELECT 1 FROM id_map
        WHERE kind = o.target_kind
          AND local IN (o.target_local, COALESCE(a.winner, o.target_local))
    ),
    EXISTS(
        SELECT 1 FROM ack_marker
        WHERE kind = o.target_kind
          AND local IN (o.target_local, COALESCE(a.winner, o.target_local))
    )
FROM outbox o
LEFT JOIN id_alias a ON a.kind = o.target_kind AND a.dropped = o.target_local
WHERE o.seq_id = ?1";

pub const RETARGET_ACK_SQL: &str = "\
INSERT INTO ack_marker (kind, local, marker, ord)
SELECT kind, ?3, marker, ord FROM ack_marker WHERE kind = ?1 AND local = ?2
ON CONFLICT(kind, local) DO NOTHING";

pub const DELETE_ACK_SQL: &str = "DELETE FROM ack_marker WHERE kind = ?1 AND local = ?2";

/// Markers kept for unbound targets. Oldest unpinned rows are evicted first.
/// If every remaining marker is pinned by a live outbox row, the table may
/// exceed this cap until a pin is released.
pub const ACK_MARKER_RETENTION: u64 = 1_024;

pub const COUNT_ACK_SQL: &str = "SELECT count(*) FROM ack_marker";

pub const NEXT_ACK_ORD_SQL: &str = "SELECT coalesce(max(ord), 0) + 1 FROM ack_marker";

pub const BOUND_LOCAL_SQL: &str = "SELECT 1 FROM id_map WHERE kind = ?1 AND local = ?2";

/// Oldest markers whose canonical target is not named by a live outbox row.
pub const EVICT_ACK_SQL: &str = "\
DELETE FROM ack_marker WHERE (kind, local) IN (
    SELECT kind, local FROM ack_marker
    WHERE NOT EXISTS (
        SELECT 1 FROM outbox o
        LEFT JOIN id_alias a ON a.kind = o.target_kind AND a.dropped = o.target_local
        WHERE o.status != 3
          AND (
            (o.target_kind = ack_marker.kind
             AND coalesce(a.winner, o.target_local) = ack_marker.local)
            OR (o.waiting_kind = ack_marker.kind AND o.waiting_local = ack_marker.local)
          )
    )
    ORDER BY ord ASC
    LIMIT ?1
)";

pub const EVICT_ACK_PLAN_SQL: &str = "\
SELECT kind, local FROM ack_marker
WHERE NOT EXISTS (
    SELECT 1 FROM outbox o
    LEFT JOIN id_alias a ON a.kind = o.target_kind AND a.dropped = o.target_local
    WHERE o.status != 3
      AND (
        (o.target_kind = ack_marker.kind
         AND coalesce(a.winner, o.target_local) = ack_marker.local)
        OR (o.waiting_kind = ack_marker.kind AND o.waiting_local = ack_marker.local)
      )
)
ORDER BY ord ASC
LIMIT 1";

/// v6 keeps every v5 row, index, trigger and constraint. `seq_id` is
/// AUTOINCREMENT and `sqlite_sequence` is seeded from the copied rows.
pub const ACK_MARKER_SQL_V6: &str = "\
CREATE TABLE ack_marker (
    kind INTEGER NOT NULL CHECK (kind >= 0 AND kind <= 65535),
    local INTEGER NOT NULL,
    marker TEXT NOT NULL CHECK (length(CAST(marker AS BLOB)) <= 64),
    ord INTEGER NOT NULL CHECK (ord >= 1),
    PRIMARY KEY (kind, local)
) STRICT, WITHOUT ROWID;
CREATE INDEX ack_marker_ord ON ack_marker (ord);
CREATE TABLE outbox_v6 (
    seq_id INTEGER PRIMARY KEY AUTOINCREMENT,
    target_kind INTEGER NOT NULL CHECK (target_kind >= 0 AND target_kind <= 65535),
    target_local INTEGER NOT NULL,
    waiting_kind INTEGER CHECK (waiting_kind IS NULL OR (waiting_kind >= 0 AND waiting_kind <= 65535)),
    waiting_local INTEGER,
    op_kind INTEGER NOT NULL CHECK (op_kind >= 0 AND op_kind <= 65535),
    payload BLOB NOT NULL CHECK (length(payload) <= 1024),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    lease_until_ms INTEGER NOT NULL CHECK (lease_until_ms >= 0),
    next_retry_at_ms INTEGER NOT NULL CHECK (next_retry_at_ms >= 0),
    attempts INTEGER NOT NULL CHECK (attempts >= 0 AND attempts <= 255),
    status INTEGER NOT NULL CHECK (status IN (0, 1, 2, 3)),
    claimable INTEGER NOT NULL DEFAULT 1 CHECK (claimable IN (0, 1)),
    lease_gen INTEGER NOT NULL DEFAULT 0 CHECK (lease_gen >= 0),
    failed_at_ms INTEGER NOT NULL DEFAULT 0 CHECK (failed_at_ms >= 0),
    CHECK (
        (waiting_kind IS NULL AND waiting_local IS NULL)
        OR (waiting_kind IS NOT NULL AND waiting_local IS NOT NULL)
    )
) STRICT;
INSERT INTO outbox_v6 (
    seq_id, target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
    created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status, claimable,
    lease_gen, failed_at_ms
)
SELECT seq_id, target_kind, target_local, waiting_kind, waiting_local, op_kind, payload,
    created_at_ms, lease_until_ms, next_retry_at_ms, attempts, status, claimable,
    lease_gen, failed_at_ms
FROM outbox;
DROP TABLE outbox;
ALTER TABLE outbox_v6 RENAME TO outbox;
CREATE INDEX outbox_waiting_remote ON outbox (waiting_kind, waiting_local, seq_id) WHERE status = 2;
CREATE INDEX outbox_failed ON outbox (created_at_ms, seq_id) WHERE status = 3;
CREATE INDEX outbox_claim ON outbox (created_at_ms, seq_id) WHERE claimable = 1 AND status = 0;
CREATE INDEX outbox_due_retry ON outbox (next_retry_at_ms, seq_id) WHERE status = 0 AND claimable = 0;
CREATE INDEX outbox_ready_pending ON outbox (next_retry_at_ms, seq_id) WHERE status = 0 AND claimable = 1;
CREATE INDEX outbox_due_lease ON outbox (lease_until_ms, seq_id) WHERE status = 1;
CREATE INDEX outbox_failed_age ON outbox (failed_at_ms, seq_id) WHERE status = 3;
CREATE TRIGGER outbox_claimable_insert BEFORE INSERT ON outbox
WHEN NEW.claimable = 1 AND NEW.status != 0
BEGIN SELECT RAISE(ABORT, 'outbox claimable'); END;
CREATE TRIGGER outbox_claimable_update BEFORE UPDATE ON outbox
WHEN NEW.claimable = 1 AND NEW.status != 0
BEGIN SELECT RAISE(ABORT, 'outbox claimable'); END;
";
