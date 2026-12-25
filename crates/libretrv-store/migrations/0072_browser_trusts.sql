-- Schema version 72: the browsers that skip an account's 2FA code (`crate::trusts`), by the SHA-256 of the token in
-- the browser's cookie. A trust ends at its time, on the account page, and with the password, every sign-in or 2FA.
CREATE TABLE browser_trusts (
    token_hash BLOB    PRIMARY KEY CHECK (length(token_hash) = 32),
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    device     TEXT    NOT NULL,
    created_at TEXT    NOT NULL,
    expires_at TEXT    NOT NULL,
    used_at    TEXT
) STRICT, WITHOUT ROWID;

CREATE INDEX browser_trusts_by_account ON browser_trusts (account_id);
