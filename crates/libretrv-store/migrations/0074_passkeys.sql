-- Schema version 74: the passkeys that sign an account in on the website (`crate::passkeys`). `credential` is its public
-- key and state as the web page's WebAuthn library writes them; it opens nothing. `handle` is the random name that an
-- account goes by in its passkeys.
CREATE TABLE passkeys (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id    INTEGER NOT NULL REFERENCES accounts (id),
    credential_id BLOB    NOT NULL UNIQUE,
    credential    TEXT    NOT NULL,
    name          TEXT    NOT NULL,
    created_at    TEXT    NOT NULL,
    used_at       TEXT
) STRICT;
CREATE INDEX passkeys_account ON passkeys (account_id);

CREATE TABLE passkey_handles (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    handle     BLOB    NOT NULL UNIQUE CHECK (length(handle) = 16)
) STRICT;
