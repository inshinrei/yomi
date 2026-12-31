/// Cap on a persisted upload URL. The URL carries no session secrets.
pub const UPLOAD_URL_MAX_BYTES: usize = 2_048;
/// Active upload jobs. Overflow is backpressure (`Constraint`).
pub const UPLOAD_JOB_CAP: usize = 32;
/// Default chunk size: 1 MiB minus 1, matching Content-Range uploads.
pub const UPLOAD_CHUNK_BYTES: u32 = 1_048_575;

/// v8 keeps every v7 row, stores resumable upload jobs, and records
/// per-parent send-order barriers derived from those jobs.
pub const UPLOAD_SQL_V8: &str = "\
CREATE TABLE upload_job (
    upload_id INTEGER PRIMARY KEY,
    parent_kind INTEGER NOT NULL CHECK (parent_kind >= 0 AND parent_kind <= 65535),
    parent_local INTEGER NOT NULL,
    blob BLOB NOT NULL CHECK (length(blob) = 16),
    total_bytes INTEGER NOT NULL CHECK (total_bytes >= 0),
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
    CHECK (acked_offset <= total_bytes)
) STRICT;
CREATE INDEX upload_job_parent ON upload_job (parent_kind, parent_local, upload_id);
CREATE INDEX upload_job_created ON upload_job (created_at_ms, upload_id);
CREATE TABLE send_barrier (
    parent_kind INTEGER NOT NULL CHECK (parent_kind >= 0 AND parent_kind <= 65535),
    parent_local INTEGER NOT NULL,
    PRIMARY KEY (parent_kind, parent_local)
) STRICT, WITHOUT ROWID;
";

pub const INSERT_UPLOAD_SQL: &str = "\
INSERT INTO upload_job (
    parent_kind, parent_local, blob, total_bytes, chunk_bytes, acked_offset,
    upload_url, create_url, created_at_ms
) VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, ?6, ?7)";

pub const SELECT_UPLOAD_SQL: &str = "\
SELECT upload_id, parent_kind, parent_local, blob, total_bytes, chunk_bytes,
    acked_offset, upload_url, create_url, created_at_ms
FROM upload_job WHERE upload_id = ?1";

pub const LIST_UPLOAD_SQL: &str = "\
SELECT upload_id, parent_kind, parent_local, blob, total_bytes, chunk_bytes,
    acked_offset, upload_url, create_url, created_at_ms
FROM upload_job
ORDER BY created_at_ms ASC, upload_id ASC";

pub const COUNT_UPLOAD_SQL: &str = "SELECT count(*) FROM upload_job";

pub const COUNT_UPLOAD_PARENT_SQL: &str = "\
SELECT count(*) FROM upload_job WHERE parent_kind = ?1 AND parent_local = ?2";

pub const UPDATE_UPLOAD_SQL: &str = "\
UPDATE upload_job SET acked_offset = ?2, upload_url = ?3 WHERE upload_id = ?1";

pub const DELETE_UPLOAD_SQL: &str = "DELETE FROM upload_job WHERE upload_id = ?1";

pub const INSERT_BARRIER_SQL: &str = "\
INSERT OR IGNORE INTO send_barrier (parent_kind, parent_local) VALUES (?1, ?2)";

pub const DELETE_BARRIER_SQL: &str = "\
DELETE FROM send_barrier WHERE parent_kind = ?1 AND parent_local = ?2";

pub const SELECT_BARRIER_SQL: &str = "\
SELECT 1 FROM send_barrier WHERE parent_kind = ?1 AND parent_local = ?2";
