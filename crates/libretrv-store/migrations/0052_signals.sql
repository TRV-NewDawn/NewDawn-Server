-- Schema version 52: what trvd saw of an account that a fair player's client does not do, or hardly ever, one row an
-- episode (`crate::signals`): the same kind in the same world, over once 10 minutes pass without it. Numbers and
-- names of things alone, never chat and never an address. Pruned by age. Times are RFC 3339 UTC text.
CREATE TABLE signals (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    kind       TEXT    NOT NULL,
    world      INTEGER,
    first_at   TEXT    NOT NULL,
    last_at    TEXT    NOT NULL,
    count      INTEGER NOT NULL CHECK (count > 0),
    worst      REAL,
    detail     TEXT    NOT NULL
) STRICT;

CREATE INDEX signals_by_account ON signals (account_id, last_at);
CREATE INDEX signals_by_age ON signals (last_at);

-- What an admin made of an account's signals up to `at`; the audit log keeps those before it.
CREATE TABLE signal_reviews (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    at         TEXT    NOT NULL,
    author     TEXT    NOT NULL,
    cheating   INTEGER NOT NULL CHECK (cheating IN (0, 1)),
    note       TEXT    NOT NULL
) STRICT;
