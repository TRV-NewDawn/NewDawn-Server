-- Schema version 62: the first places of every ended contest (`crate::metrics`), which the scores of its period do not
-- outlive. `reset` is the contest's own: 1 daily, 2 weekly.
CREATE TABLE contest_podiums (
    period_ends INTEGER NOT NULL,
    board       INTEGER NOT NULL,
    account_id  INTEGER NOT NULL REFERENCES accounts (id),
    reset       INTEGER NOT NULL CHECK (reset IN (1, 2)),
    rank        INTEGER NOT NULL CHECK (rank >= 1),
    score       REAL    NOT NULL,
    PRIMARY KEY (period_ends, board, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX contest_podiums_by_account ON contest_podiums (account_id);
