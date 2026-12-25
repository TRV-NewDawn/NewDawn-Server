-- Schema version 57: the mails trvd sends. One that waits is sent in the background, with growing pauses, until it goes
-- out or a day has passed; then its address and its text are emptied and what became of it stays for 30 days. A code goes
-- out at once and only what became of it is written. A mail with a link names none here: the link is made as it is sent.
CREATE TABLE mails (
    id         INTEGER PRIMARY KEY,
    kind       TEXT    NOT NULL,
    account_id INTEGER REFERENCES accounts (id),
    recipient  TEXT,
    content    TEXT,
    created_at TEXT    NOT NULL,
    next_at    TEXT,
    tries      INTEGER NOT NULL DEFAULT 0 CHECK (tries >= 0),
    done_at    TEXT,
    outcome    TEXT    NOT NULL CHECK (outcome IN ('waiting', 'sent', 'failed')),
    -- Why the last try failed, without the address.
    why        TEXT    NOT NULL DEFAULT '',
    CHECK (CASE outcome
        WHEN 'waiting' THEN recipient IS NOT NULL AND content IS NOT NULL AND next_at IS NOT NULL AND done_at IS NULL
        ELSE recipient IS NULL AND content IS NULL AND next_at IS NULL AND done_at IS NOT NULL
    END)
) STRICT;

CREATE INDEX mails_waiting ON mails (next_at) WHERE outcome = 'waiting';
CREATE INDEX mails_by_account ON mails (account_id);

-- The SHA-256 of the token in each mailed link that sets a new password and was not used yet.
CREATE TABLE password_resets (
    token_hash BLOB    PRIMARY KEY CHECK (length(token_hash) = 32),
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    expires_at TEXT    NOT NULL
) STRICT, WITHOUT ROWID;

CREATE INDEX password_resets_by_account ON password_resets (account_id);

-- The accounts whose players asked to have them erased, each until its week to change one's mind is over.
CREATE TABLE account_deletions (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    asked_at   TEXT    NOT NULL,
    due_at     TEXT    NOT NULL
) STRICT;
