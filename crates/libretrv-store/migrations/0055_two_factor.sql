-- Schema version 55: how an account proves itself after its password: the secret of its authenticator app, or NULL for
-- codes mailed to its proven address. `last_step` is the time step of the last app code taken, which none before it
-- passes. Kept while an admin has the switch off.
CREATE TABLE two_factor (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    secret     BLOB    CHECK (length(secret) = 20),
    last_step  INTEGER NOT NULL DEFAULT 0,
    set_at     TEXT    NOT NULL
) STRICT;

-- The SHA-256 of each recovery code not used yet.
CREATE TABLE recovery_codes (
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    hash       BLOB    NOT NULL CHECK (length(hash) = 32),
    PRIMARY KEY (account_id, hash)
) STRICT, WITHOUT ROWID;

-- Whether the ticket was given for a password alone, so that its login waits for a code in the game's box.
ALTER TABLE auth_tickets ADD COLUMN needs_code INTEGER NOT NULL DEFAULT 0 CHECK (needs_code IN (0, 1));
