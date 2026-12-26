-- Schema version 80: builds that players show and vote on, in rounds (`crate::showcase`). Times are Unix ms.
CREATE TABLE showcase_rounds (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    title     TEXT    NOT NULL CHECK (title <> ''),
    -- What a voter has played at least.
    minutes   INTEGER NOT NULL CHECK (minutes >= 0),
    -- How many places it has.
    winners   INTEGER NOT NULL CHECK (winners > 0),
    opened_at INTEGER NOT NULL,
    closed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX showcase_rounds_open ON showcase_rounds (1) WHERE closed_at IS NULL;

CREATE TABLE showcase_entries (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    round_id     INTEGER NOT NULL REFERENCES showcase_rounds (id) ON DELETE CASCADE,
    account_id   INTEGER NOT NULL REFERENCES accounts (id),
    -- The slot of a cornerstone, or the club whose world it is.
    slot         INTEGER CHECK (slot BETWEEN 0 AND 3),
    club_id      INTEGER REFERENCES clubs (id) ON DELETE SET NULL,
    club_name    TEXT,
    title        TEXT    NOT NULL CHECK (title <> ''),
    text         TEXT    NOT NULL,
    state        TEXT    NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'shown', 'refused')),
    reason       TEXT,
    submitted_at INTEGER NOT NULL,
    -- Set when its round closes.
    votes        INTEGER,
    place        INTEGER,
    CHECK ((slot IS NULL) <> (club_name IS NULL)),
    UNIQUE (round_id, account_id)
) STRICT;
CREATE UNIQUE INDEX showcase_entries_club ON showcase_entries (round_id, club_id)
    WHERE club_id IS NOT NULL AND state <> 'refused';
CREATE INDEX showcase_entries_account ON showcase_entries (account_id);

CREATE TABLE showcase_pictures (
    entry_id INTEGER PRIMARY KEY REFERENCES showcase_entries (id) ON DELETE CASCADE,
    png      BLOB    NOT NULL
) STRICT;

-- One vote of an account in a round.
CREATE TABLE showcase_votes (
    round_id   INTEGER NOT NULL REFERENCES showcase_rounds (id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    entry_id   INTEGER NOT NULL REFERENCES showcase_entries (id) ON DELETE CASCADE,
    voted_at   INTEGER NOT NULL,
    PRIMARY KEY (round_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX showcase_votes_entry ON showcase_votes (entry_id);
CREATE INDEX showcase_votes_account ON showcase_votes (account_id);
