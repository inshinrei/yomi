/// v10 keeps every v9 row, stores an order-preserving rank, and a write rev.
/// `rank` is `local` encoded as `local XOR (1 << 63)` so SQLite INTEGER order
/// matches `u64` order. Existing rows get `rev = 1`.
pub const ENTITY_RANK_SQL_V10: &str = "\
ALTER TABLE entity ADD COLUMN rank INTEGER NOT NULL DEFAULT 0;
ALTER TABLE entity ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;
UPDATE entity SET rank = ((local | -9223372036854775808) - (local & -9223372036854775808)), rev = 1;
CREATE INDEX entity_kind_rank ON entity (kind, rank, local);
CREATE INDEX entity_parent_rank ON entity (
    kind, parent_kind, parent_local, rank, local
) WHERE parent_kind IS NOT NULL;
";

/// One-statement put. Parent mode: 0 Keep, 1 Set, 2 Clear.
/// Rank mode: 0 Keep, 1 Set. A new Keep row stores rank = local (encoded).
pub const UPSERT_ENTITY_SQL: &str = "\
INSERT INTO entity (kind, local, bytes, parent_kind, parent_local, rank, rev)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)
ON CONFLICT(kind, local) DO UPDATE SET
    bytes = excluded.bytes,
    parent_kind = CASE ?7 WHEN 0 THEN entity.parent_kind ELSE excluded.parent_kind END,
    parent_local = CASE ?7 WHEN 0 THEN entity.parent_local ELSE excluded.parent_local END,
    rank = CASE ?8 WHEN 0 THEN entity.rank ELSE excluded.rank END,
    rev = entity.rev + 1";

pub const LIST_ENTITY_KIND_SQL: &str = "\
SELECT local, parent_kind, parent_local, rank, rev, bytes
FROM entity WHERE kind = ?1
ORDER BY rank, (local < 0), local LIMIT ?2";

pub const LIST_ENTITY_PARENT_SQL: &str = "\
SELECT local, parent_kind, parent_local, rank, rev, bytes
FROM entity
WHERE kind = ?1 AND parent_kind = ?2 AND parent_local = ?3
ORDER BY rank, (local < 0), local LIMIT ?4";

pub const SELECT_ENTITY_REV_SQL: &str = "SELECT rev FROM entity WHERE kind = ?1 AND local = ?2";
