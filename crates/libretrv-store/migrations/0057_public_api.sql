-- Schema version 57: what a player lets strangers see (`crate::visibility`), a profile nobody sees until its player
-- shows it. And of an app (`crate::oauth`), the limit of its own, and the secret
-- before its last one while that still works.
ALTER TABLE accounts ADD COLUMN public_profile INTEGER NOT NULL DEFAULT 0 CHECK (public_profile IN (0, 1));
ALTER TABLE accounts ADD COLUMN off_boards INTEGER NOT NULL DEFAULT 0 CHECK (off_boards IN (0, 1));

-- Requests a minute for one player; NULL for the limit that all have.
ALTER TABLE oauth_apps ADD COLUMN per_minute INTEGER CHECK (per_minute BETWEEN 1 AND 6000);

ALTER TABLE oauth_apps ADD COLUMN old_secret_hash BLOB CHECK (length(old_secret_hash) = 32);
ALTER TABLE oauth_apps ADD COLUMN old_secret_until TEXT
    CHECK ((old_secret_until IS NULL) = (old_secret_hash IS NULL));

-- What each app asked on each UTC day (YYYY-MM-DD); `requests` counts the other two in.
CREATE TABLE oauth_app_days (
    app_id   INTEGER NOT NULL REFERENCES oauth_apps (id) ON DELETE CASCADE,
    day      TEXT    NOT NULL,
    requests INTEGER NOT NULL,
    errors   INTEGER NOT NULL,
    limited  INTEGER NOT NULL,
    PRIMARY KEY (app_id, day)
) STRICT, WITHOUT ROWID;
