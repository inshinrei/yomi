/// v10 keeps every v9 row and stores a persisted list sort key.
/// Existing rows backfill `rank = local`. New inserts default the same way.
pub const ENTITY_RANK_SQL_V10: &str = "\
ALTER TABLE entity ADD COLUMN rank INTEGER NOT NULL DEFAULT 0;
UPDATE entity SET rank = local;
CREATE INDEX entity_kind_rank ON entity (kind, rank, local);
CREATE INDEX entity_parent_rank ON entity (
    kind, parent_kind, parent_local, rank, local
) WHERE parent_kind IS NOT NULL;
";

pub const LIST_ENTITY_KIND_SQL: &str = "\
SELECT local, parent_kind, parent_local, rank, bytes
FROM entity WHERE kind = ?1
ORDER BY rank, local LIMIT ?2";

pub const LIST_ENTITY_PARENT_SQL: &str = "\
SELECT local, parent_kind, parent_local, rank, bytes
FROM entity
WHERE kind = ?1 AND parent_kind = ?2 AND parent_local = ?3
ORDER BY rank, local LIMIT ?4";

pub const UPDATE_ENTITY_RANK_SQL: &str =
    "UPDATE entity SET rank = ?3 WHERE kind = ?1 AND local = ?2";

pub const SELECT_ENTITY_RANK_SQL: &str = "SELECT rank FROM entity WHERE kind = ?1 AND local = ?2";
