/// v9 keeps every v8 row and stores an optional entity parent for list queries.
pub const ENTITY_PARENT_SQL_V9: &str = "\
ALTER TABLE entity ADD COLUMN parent_kind INTEGER CHECK (
    parent_kind IS NULL OR (parent_kind >= 0 AND parent_kind <= 65535)
);
ALTER TABLE entity ADD COLUMN parent_local INTEGER;
CREATE INDEX entity_parent ON entity (parent_kind, parent_local)
    WHERE parent_kind IS NOT NULL;
CREATE TRIGGER entity_parent_insert BEFORE INSERT ON entity
WHEN (NEW.parent_kind IS NULL) != (NEW.parent_local IS NULL)
BEGIN SELECT RAISE(ABORT, 'entity parent'); END;
CREATE TRIGGER entity_parent_update BEFORE UPDATE ON entity
WHEN (NEW.parent_kind IS NULL) != (NEW.parent_local IS NULL)
BEGIN SELECT RAISE(ABORT, 'entity parent'); END;
";

pub const SELECT_ENTITY_PARENT_SQL: &str = "\
SELECT parent_kind, parent_local FROM entity WHERE kind = ?1 AND local = ?2";

pub const UPDATE_ENTITY_PARENT_SQL: &str = "\
UPDATE entity SET parent_kind = ?3, parent_local = ?4 WHERE kind = ?1 AND local = ?2";
