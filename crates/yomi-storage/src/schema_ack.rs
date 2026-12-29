/// One statement: lease fields, one-hop alias, chain flag, remote and marker presence.
pub const LEASE_ACK_SQL: &str = "\
SELECT o.status, o.lease_gen, o.op_kind, o.target_kind, o.target_local,
    a.winner,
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

pub const TARGET_ACK_SQL: &str = "\
SELECT
    a.winner,
    CASE WHEN a.winner IS NULL THEN NULL ELSE (
        SELECT winner FROM id_alias WHERE kind = ?1 AND dropped = a.winner
    ) END,
    EXISTS(
        SELECT 1 FROM id_map
        WHERE kind = ?1 AND local IN (?2, COALESCE(a.winner, ?2))
    ),
    EXISTS(
        SELECT 1 FROM ack_marker
        WHERE kind = ?1 AND local IN (?2, COALESCE(a.winner, ?2))
    )
FROM (SELECT 1)
LEFT JOIN id_alias a ON a.kind = ?1 AND a.dropped = ?2";

pub const CANONICAL_LOCAL_SQL: &str = "\
SELECT a.winner,
    CASE WHEN a.winner IS NULL THEN NULL ELSE (
        SELECT winner FROM id_alias WHERE kind = ?1 AND dropped = a.winner
    ) END
FROM (SELECT 1)
LEFT JOIN id_alias a ON a.kind = ?1 AND a.dropped = ?2";

pub const RETARGET_ACK_SQL: &str = "\
INSERT INTO ack_marker (kind, local, marker)
SELECT kind, ?3, marker FROM ack_marker WHERE kind = ?1 AND local = ?2
ON CONFLICT(kind, local) DO NOTHING";

pub const DELETE_ACK_SQL: &str = "DELETE FROM ack_marker WHERE kind = ?1 AND local = ?2";
