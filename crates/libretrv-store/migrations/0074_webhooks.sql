-- Schema version 74: the addresses of other programs that are told of events (`crate::webhooks`). The address and the
-- key are secrets: who has the address of a chat's webhook can write there.
CREATE TABLE webhooks (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    name          TEXT    NOT NULL CHECK (name <> ''),
    url           TEXT    NOT NULL,
    host          TEXT    NOT NULL,
    format        TEXT    NOT NULL CHECK (format IN ('json', 'discord')),
    kinds         TEXT    NOT NULL CHECK (json_valid(kinds)),
    signing_key   TEXT    NOT NULL,
    created_at    TEXT    NOT NULL,
    created_by    TEXT    NOT NULL,
    -- The last event it was told of, or that is not for it.
    cursor        INTEGER NOT NULL,
    is_on         INTEGER NOT NULL DEFAULT 1 CHECK (is_on IN (0, 1)),
    -- The tries since the last one that worked, since when, and when the next one is.
    tries         INTEGER NOT NULL DEFAULT 0,
    failing_since TEXT,
    next_at       TEXT,
    -- What went wrong last; kept when that switched it off.
    why           TEXT    NOT NULL DEFAULT '',
    sent_at       TEXT
) STRICT;
