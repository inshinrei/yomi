/// Cap on a persisted upload URL. The URL carries no session secrets.
pub const UPLOAD_URL_MAX_BYTES: usize = 2_048;
/// Active upload jobs. Overflow is backpressure (`Constraint`).
pub const UPLOAD_JOB_CAP: usize = 32;
/// Default chunk size: 1 MiB minus 1, matching Content-Range uploads.
pub const UPLOAD_CHUNK_BYTES: u32 = 1_048_575;

/// v8 keeps every v7 row, adds an optional outbox send-order parent, and
/// stores resumable upload jobs. A live upload row is the parent barrier.
pub const UPLOAD_SQL_V8: &str = "\
ALTER TABLE outbox ADD COLUMN parent_kind INTEGER CHECK (
    parent_kind IS NULL OR (parent_kind >= 0 AND parent_kind <= 65535)
);
ALTER TABLE outbox ADD COLUMN parent_local INTEGER;
CREATE INDEX outbox_send_parent ON outbox (parent_kind, parent_local)
    WHERE parent_kind IS NOT NULL;
CREATE TRIGGER outbox_parent_insert BEFORE INSERT ON outbox
WHEN (NEW.parent_kind IS NULL) != (NEW.parent_local IS NULL)
BEGIN SELECT RAISE(ABORT, 'outbox parent'); END;
CREATE TRIGGER outbox_parent_update BEFORE UPDATE ON outbox
WHEN (NEW.parent_kind IS NULL) != (NEW.parent_local IS NULL)
BEGIN SELECT RAISE(ABORT, 'outbox parent'); END;
CREATE TABLE upload_job (
    upload_id INTEGER PRIMARY KEY,
    parent_kind INTEGER NOT NULL CHECK (parent_kind >= 0 AND parent_kind <= 65535),
    parent_local INTEGER NOT NULL,
    blob BLOB NOT NULL CHECK (length(blob) = 16),
    total_bytes INTEGER NOT NULL CHECK (total_bytes >= 1),
    chunk_bytes INTEGER NOT NULL CHECK (chunk_bytes >= 1 AND chunk_bytes <= 1048575),
    acked_offset INTEGER NOT NULL CHECK (acked_offset >= 0),
    upload_url TEXT CHECK (
        upload_url IS NULL
        OR (
            length(CAST(upload_url AS BLOB)) >= 1
            AND length(CAST(upload_url AS BLOB)) <= 2048
        )
    ),
    create_url TEXT NOT NULL CHECK (
        length(CAST(create_url AS BLOB)) >= 1
        AND length(CAST(create_url AS BLOB)) <= 2048
    ),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    after_seq INTEGER NOT NULL CHECK (after_seq >= 0),
    CHECK (acked_offset <= total_bytes)
) STRICT;
CREATE INDEX upload_job_parent ON upload_job (parent_kind, parent_local, after_seq);
CREATE INDEX upload_job_created ON upload_job (created_at_ms, upload_id);
";

pub const INSERT_UPLOAD_SQL: &str = "\
INSERT INTO upload_job (
    parent_kind, parent_local, blob, total_bytes, chunk_bytes, acked_offset,
    upload_url, create_url, created_at_ms, after_seq
) VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, ?6, ?7, ?8)";

pub const SELECT_UPLOAD_SQL: &str = "\
SELECT upload_id, parent_kind, parent_local, blob, total_bytes, chunk_bytes,
    acked_offset, upload_url, create_url, created_at_ms, after_seq
FROM upload_job WHERE upload_id = ?1";

pub const LIST_UPLOAD_SQL: &str = "\
SELECT upload_id, parent_kind, parent_local, blob, total_bytes, chunk_bytes,
    acked_offset, upload_url, create_url, created_at_ms, after_seq
FROM upload_job
ORDER BY created_at_ms ASC, upload_id ASC";

pub const MAX_OUTBOX_SEQ_SQL: &str = "SELECT COALESCE(MAX(seq_id), 0) FROM outbox";

pub const COUNT_UPLOAD_SQL: &str = "SELECT count(*) FROM upload_job";

pub const UPDATE_UPLOAD_SQL: &str = "\
UPDATE upload_job SET acked_offset = ?2, upload_url = ?3 WHERE upload_id = ?1";

pub const DELETE_UPLOAD_SQL: &str = "DELETE FROM upload_job WHERE upload_id = ?1";

pub const SET_OUTBOX_PARENT_SQL: &str = "\
UPDATE outbox SET parent_kind = ?2, parent_local = ?3 WHERE seq_id = ?1";
