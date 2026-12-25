-- Schema version 54: the apps that may ask players for their data over the HTTP API (`crate::oauth`), what each player
-- allowed, and the codes and tokens that came of it, by the SHA-256 of their text. Times are RFC 3339 UTC text.
CREATE TABLE oauth_apps (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    client_id   TEXT    NOT NULL UNIQUE,
    name        TEXT    NOT NULL,
    about       TEXT    NOT NULL,
    homepage    TEXT,
    -- NULL for an app that cannot keep a secret.
    secret_hash BLOB    CHECK (length(secret_hash) = 32),
    -- JSON lists of text.
    redirects   TEXT    NOT NULL,
    scopes      TEXT    NOT NULL,
    created_at  TEXT    NOT NULL,
    disabled_at TEXT
) STRICT;

CREATE TABLE oauth_grants (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    app_id     INTEGER NOT NULL REFERENCES oauth_apps (id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    scopes     TEXT    NOT NULL,
    granted_at TEXT    NOT NULL,
    used_at    TEXT,
    UNIQUE (app_id, account_id)
) STRICT;

CREATE INDEX oauth_grants_by_account ON oauth_grants (account_id);

-- `family` is the hash of the code that each came from: what is used twice ends its whole family.
CREATE TABLE oauth_tokens (
    hash       BLOB    PRIMARY KEY CHECK (length(hash) = 32),
    kind       TEXT    NOT NULL CHECK (kind IN ('code', 'access', 'refresh')),
    grant_id   INTEGER NOT NULL REFERENCES oauth_grants (id) ON DELETE CASCADE,
    family     BLOB    NOT NULL CHECK (length(family) = 32),
    scopes     TEXT    NOT NULL,
    expires_at TEXT    NOT NULL,
    spent_at   TEXT,
    redirect   TEXT,
    challenge  BLOB    CHECK (length(challenge) = 32),
    CHECK ((kind = 'code') = (redirect IS NOT NULL AND challenge IS NOT NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX oauth_tokens_by_grant ON oauth_tokens (grant_id);
CREATE INDEX oauth_tokens_by_family ON oauth_tokens (family);
CREATE INDEX oauth_tokens_by_age ON oauth_tokens (expires_at);
