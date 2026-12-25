-- Schema version 64: whether the server's parts work, for the website's status page (`crate::status`). Neither table
-- says why one does not. Times are Unix milliseconds, `day` is Unix days in UTC.
CREATE TABLE status_now (
    part       TEXT    PRIMARY KEY,
    state      TEXT    NOT NULL CHECK (state IN ('up', 'down', 'unknown')),
    since      INTEGER NOT NULL,
    checked_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE TABLE status_days (
    part  TEXT    NOT NULL,
    day   INTEGER NOT NULL,
    looks INTEGER NOT NULL CHECK (looks >= 1),
    down  INTEGER NOT NULL CHECK (down BETWEEN 0 AND looks),
    PRIMARY KEY (part, day)
) STRICT, WITHOUT ROWID;
