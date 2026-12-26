-- Schema version 80: the players' stream overlays (`crate::overlays`), at most one each: what the page behind its link
-- shows, and how. Who has the link's key sees that, so the key is a secret.
CREATE TABLE stream_overlays (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    link_key   TEXT    NOT NULL UNIQUE,
    created_at TEXT    NOT NULL,
    mastery    INTEGER NOT NULL CHECK (mastery IN (0, 1)),
    power_rank INTEGER NOT NULL CHECK (power_rank IN (0, 1)),
    drops      INTEGER NOT NULL CHECK (drops IN (0, 1)),
    timers     INTEGER NOT NULL CHECK (timers IN (0, 1)),
    dark_text  INTEGER NOT NULL CHECK (dark_text IN (0, 1)),
    size       TEXT    NOT NULL CHECK (size IN ('small', 'medium', 'large'))
) STRICT;
