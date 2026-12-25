-- Schema version 65: what a banned player is told, and its appeal (`crate::appeals`).

-- What the player reads of why; NULL for nothing. `reason` is the admins' own and is never shown to it.
ALTER TABLE sanctions ADD COLUMN told TEXT;

-- One of a ban. `answered_by` is the admin, for the admins alone; `lifted` whether the answer lifted the ban.
CREATE TABLE appeals (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id  INTEGER NOT NULL REFERENCES accounts (id),
    sanction_id INTEGER NOT NULL UNIQUE REFERENCES sanctions (id) ON DELETE CASCADE,
    text        TEXT    NOT NULL,
    created_at  TEXT    NOT NULL,
    reply       TEXT,
    answered_at TEXT,
    answered_by TEXT,
    lifted      INTEGER NOT NULL DEFAULT 0 CHECK (lifted IN (0, 1)),
    CHECK ((reply IS NULL) = (answered_at IS NULL)),
    CHECK (reply IS NOT NULL OR (answered_by IS NULL AND lifted = 0))
) STRICT;
CREATE INDEX appeals_by_account ON appeals (account_id, id);
CREATE INDEX appeals_open ON appeals (id) WHERE reply IS NULL;
