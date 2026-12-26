-- Schema version 81: what all players work toward together (`crate::goals`). `counted` rises in the commit that writes the
-- counters it is made of. Times are Unix ms.
CREATE TABLE goals (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    title      TEXT    NOT NULL CHECK (title <> ''),
    text       TEXT    NOT NULL DEFAULT '',
    counts     TEXT    NOT NULL,
    -- The `KPlayerMetric` ids it adds up.
    metrics    TEXT    NOT NULL CHECK (json_valid(metrics)),
    target     INTEGER NOT NULL CHECK (target > 0),
    counted    INTEGER NOT NULL DEFAULT 0 CHECK (counted >= 0),
    starts_at  INTEGER NOT NULL,
    ends_at    INTEGER NOT NULL CHECK (ends_at > starts_at),
    -- What a player adds at least to have taken part.
    least      INTEGER NOT NULL DEFAULT 1 CHECK (least > 0),
    gift       TEXT    CHECK (gift IS NULL OR json_valid(gift)),
    for_all    INTEGER NOT NULL DEFAULT 0 CHECK (for_all IN (0, 1)),
    -- Whether the feature is on, which the counting asks here.
    running    INTEGER NOT NULL DEFAULT 0 CHECK (running IN (0, 1)),
    -- The last step told in chat.
    told       INTEGER NOT NULL DEFAULT 0,
    reached_at INTEGER,
    -- When every gift was given.
    paid_at    INTEGER
) STRICT;

CREATE TABLE goal_parts (
    goal_id    INTEGER NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    amount     INTEGER NOT NULL CHECK (amount > 0),
    PRIMARY KEY (goal_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX goal_parts_account ON goal_parts (account_id);

-- Written with the claim, so that no account gets one twice.
CREATE TABLE goal_gifts (
    goal_id    INTEGER NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    given_at   INTEGER NOT NULL,
    PRIMARY KEY (goal_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX goal_gifts_account ON goal_gifts (account_id);
