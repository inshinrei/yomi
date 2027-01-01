/// v10 keeps every v9 row, stores an order-preserving rank, a write rev, and
/// an order-preserving local tiebreak.
///
/// `IdMap::mint_raw` issues locals from 1 and only stops at `u64::MAX`
/// (`checked_add`). `put_entity` also accepts any `u64` local and
/// `note_local` records it. Locals are therefore not capped below `2^63`,
/// so the list tiebreak cannot be raw `local`: SQLite INTEGER order would
/// put values `>= 2^63` first. `local_order` stores `local XOR (1 << 63)`.
/// `rank` uses the same encoding. Existing rows get `rev = 1`.
pub const ENTITY_RANK_SQL_V10: &str = "\
ALTER TABLE entity ADD COLUMN rank INTEGER NOT NULL DEFAULT 0;
ALTER TABLE entity ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;
ALTER TABLE entity ADD COLUMN local_order INTEGER NOT NULL DEFAULT 0;
UPDATE entity SET
    rank = ((local | -9223372036854775808) - (local & -9223372036854775808)),
    local_order = ((local | -9223372036854775808) - (local & -9223372036854775808)),
    rev = 1;
CREATE INDEX entity_kind_rank ON entity (kind, rank, local_order);
CREATE INDEX entity_parent_rank ON entity (
    kind, parent_kind, parent_local, rank, local_order
) WHERE parent_kind IS NOT NULL;
";

/// v11 keeps every v10 row. Rank indexes gain `rev` as a trailing covered
/// column so a painted stamp scan can stay index-only.
pub const ENTITY_RANK_SQL_V11: &str = "\
DROP INDEX entity_kind_rank;
DROP INDEX entity_parent_rank;
CREATE INDEX entity_kind_rank ON entity (kind, rank, local_order, rev);
CREATE INDEX entity_parent_rank ON entity (
    kind, parent_kind, parent_local, rank, local_order, rev
) WHERE parent_kind IS NOT NULL;
";

/// One-statement put. Parent mode: 0 Keep, 1 Set, 2 Clear.
/// Rank mode: 0 Keep, 1 Set. A new Keep row stores rank = local (encoded).
/// `local_order` is the encoded local and does not change on conflict.
pub const UPSERT_ENTITY_SQL: &str = "\
INSERT INTO entity (kind, local, bytes, parent_kind, parent_local, rank, rev, local_order)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?9)
ON CONFLICT(kind, local) DO UPDATE SET
    bytes = excluded.bytes,
    parent_kind = CASE ?7 WHEN 0 THEN entity.parent_kind ELSE excluded.parent_kind END,
    parent_local = CASE ?7 WHEN 0 THEN entity.parent_local ELSE excluded.parent_local END,
    rank = CASE ?8 WHEN 0 THEN entity.rank ELSE excluded.rank END,
    rev = entity.rev + 1";

/// Kind-wide painted scan. `ORDER BY rank, local_order` matches the
/// `entity_kind_rank` index, so SQLite can stop at `LIMIT`.
pub const LIST_ENTITY_KIND_SQL: &str = "\
SELECT local, parent_kind, parent_local, rank, rev, bytes
FROM entity WHERE kind = ?1
ORDER BY rank, local_order LIMIT ?2";

/// Parent-scoped painted scan. `INDEXED BY entity_parent_rank` keeps the
/// v9 `entity_parent` index from winning and forcing a temp sort.
/// `ORDER BY rank, local_order` then walks that index and stops at `LIMIT`.
pub const LIST_ENTITY_PARENT_SQL: &str = "\
SELECT local, parent_kind, parent_local, rank, rev, bytes
FROM entity INDEXED BY entity_parent_rank
WHERE kind = ?1 AND parent_kind = ?2 AND parent_local = ?3
ORDER BY rank, local_order LIMIT ?4";

/// Kind-wide painted stamp scan. `rev` is covered by `entity_kind_rank`.
pub const LIST_ENTITY_KIND_STAMP_SQL: &str = "\
SELECT local, rev
FROM entity WHERE kind = ?1
ORDER BY rank, local_order LIMIT ?2";

/// Parent-scoped painted stamp scan. `INDEXED BY entity_parent_rank` keeps
/// the covering rank index and stops at `LIMIT`.
pub const LIST_ENTITY_PARENT_STAMP_SQL: &str = "\
SELECT local, rev
FROM entity INDEXED BY entity_parent_rank
WHERE kind = ?1 AND parent_kind = ?2 AND parent_local = ?3
ORDER BY rank, local_order LIMIT ?4";

pub const SELECT_ENTITY_REV_SQL: &str = "SELECT rev FROM entity WHERE kind = ?1 AND local = ?2";

/// Keyed drain read. One statement returns the rev stamp and payload.
pub const SELECT_ENTITY_REV_BYTES_SQL: &str =
    "SELECT rev, bytes FROM entity WHERE kind = ?1 AND local = ?2";
