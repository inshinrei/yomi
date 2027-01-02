/// Rank and rev for one stored row. Keyset cursors look this up by primary key.
pub const SELECT_ENTITY_ORDER_SQL: &str =
    "SELECT rank, rev FROM entity WHERE kind = ?1 AND local = ?2";

/// Newest `limit` kind-wide stamps. Reverse index scan of `entity_kind_rank`.
pub const PAGE_KIND_LATEST_SQL: &str = "\
SELECT local, rank, rev
FROM entity WHERE kind = ?1
ORDER BY rank DESC, local_order DESC LIMIT ?2";

/// Kind-wide stamps strictly older than `(rank, local_order)`.
pub const PAGE_KIND_OLDER_SQL: &str = "\
SELECT local, rank, rev
FROM entity WHERE kind = ?1 AND (rank, local_order) < (?2, ?3)
ORDER BY rank DESC, local_order DESC LIMIT ?4";

/// Kind-wide stamps strictly newer than `(rank, local_order)`.
pub const PAGE_KIND_NEWER_SQL: &str = "\
SELECT local, rank, rev
FROM entity WHERE kind = ?1 AND (rank, local_order) > (?2, ?3)
ORDER BY rank, local_order LIMIT ?4";

/// Newest `limit` parent-scoped stamps. Reverse scan of `entity_parent_rank`.
pub const PAGE_PARENT_LATEST_SQL: &str = "\
SELECT local, rank, rev
FROM entity INDEXED BY entity_parent_rank
WHERE kind = ?1 AND parent_kind = ?2 AND parent_local = ?3
ORDER BY rank DESC, local_order DESC LIMIT ?4";

/// Parent-scoped stamps strictly older than `(rank, local_order)`.
pub const PAGE_PARENT_OLDER_SQL: &str = "\
SELECT local, rank, rev
FROM entity INDEXED BY entity_parent_rank
WHERE kind = ?1 AND parent_kind = ?2 AND parent_local = ?3
  AND (rank, local_order) < (?4, ?5)
ORDER BY rank DESC, local_order DESC LIMIT ?6";

/// Parent-scoped stamps strictly newer than `(rank, local_order)`.
pub const PAGE_PARENT_NEWER_SQL: &str = "\
SELECT local, rank, rev
FROM entity INDEXED BY entity_parent_rank
WHERE kind = ?1 AND parent_kind = ?2 AND parent_local = ?3
  AND (rank, local_order) > (?4, ?5)
ORDER BY rank, local_order LIMIT ?6";

/// Kind-wide stamps inside inclusive `(rank, local_order)` bounds.
pub const PAGE_KIND_RANGE_SQL: &str = "\
SELECT local, rank, rev
FROM entity WHERE kind = ?1
  AND (rank, local_order) >= (?2, ?3)
  AND (rank, local_order) <= (?4, ?5)
ORDER BY rank, local_order LIMIT ?6";

/// Parent-scoped stamps inside inclusive `(rank, local_order)` bounds.
pub const PAGE_PARENT_RANGE_SQL: &str = "\
SELECT local, rank, rev
FROM entity INDEXED BY entity_parent_rank
WHERE kind = ?1 AND parent_kind = ?2 AND parent_local = ?3
  AND (rank, local_order) >= (?4, ?5)
  AND (rank, local_order) <= (?6, ?7)
ORDER BY rank, local_order LIMIT ?8";
