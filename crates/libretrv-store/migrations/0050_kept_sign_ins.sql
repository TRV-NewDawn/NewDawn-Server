-- Schema version 50: the sign-ins a player told the launcher to keep (POST /launcher/signin), by the SHA-256 of
-- the token the launcher holds in its password's place. A sign-in ends 30 days after its last use, with the login's
-- password, and when the account's tickets are revoked.
CREATE TABLE kept_sign_ins (
    token_hash BLOB    PRIMARY KEY CHECK (length(token_hash) = 32),
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    created_at TEXT    NOT NULL,
    used_at    TEXT    NOT NULL
) STRICT, WITHOUT ROWID;

CREATE INDEX kept_sign_ins_by_account ON kept_sign_ins (account_id);
