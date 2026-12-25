-- Schema version 62: what players write from the launcher about something that does not work (`crate::bug_reports`).
-- Nobody's account is named; the launcher asks how its report stands with a key of which only the SHA-256 is here.
CREATE TABLE bug_reports (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    key_hash   BLOB    NOT NULL UNIQUE CHECK (length(key_hash) = 32),
    created_at TEXT    NOT NULL,
    said       TEXT    NOT NULL,
    details    TEXT    NOT NULL,
    state      TEXT    NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'fixed', 'closed')),
    answer     TEXT,
    changed_at TEXT
) STRICT;
