/// Cap on the persisted long-poll cursor. The URL is a cursor without session secrets.
pub const POLL_URL_MAX_BYTES: usize = 2_048;

/// v7 keeps every v6 row and stores the rotated fetch URL as one cursor row.
pub const POLL_CURSOR_SQL_V7: &str = "\
CREATE TABLE poll_cursor (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    url TEXT NOT NULL CHECK (
        length(CAST(url AS BLOB)) >= 1
        AND length(CAST(url AS BLOB)) <= 2048
    )
) STRICT;
";

pub const UPSERT_POLL_URL_SQL: &str = "\
INSERT INTO poll_cursor (id, url) VALUES (1, ?1)
ON CONFLICT(id) DO UPDATE SET url = excluded.url";

pub const SELECT_POLL_URL_SQL: &str = "SELECT url FROM poll_cursor WHERE id = 1";

pub const DELETE_POLL_URL_SQL: &str = "DELETE FROM poll_cursor WHERE id = 1";
