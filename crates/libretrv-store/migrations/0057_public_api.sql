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

-- Sign-ins on another device (RFC 8628) that wait for their player or for their app: the SHA-256 of the code each has.
-- `grant_id` and `granted` once the player allowed it.
CREATE TABLE oauth_devices (
    device_hash BLOB    PRIMARY KEY CHECK (length(device_hash) = 32),
    user_hash   BLOB    NOT NULL UNIQUE CHECK (length(user_hash) = 32),
    app_id      INTEGER NOT NULL REFERENCES oauth_apps (id) ON DELETE CASCADE,
    scopes      TEXT    NOT NULL,
    expires_at  TEXT    NOT NULL,
    -- Seconds between two questions of the app, and when it asked last.
    every       INTEGER NOT NULL,
    asked_at    TEXT,
    refused     INTEGER NOT NULL DEFAULT 0 CHECK (refused IN (0, 1)),
    grant_id    INTEGER REFERENCES oauth_grants (id) ON DELETE CASCADE,
    granted     TEXT,
    CHECK ((grant_id IS NULL) = (granted IS NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX oauth_devices_by_app ON oauth_devices (app_id);
CREATE INDEX oauth_devices_by_grant ON oauth_devices (grant_id);
CREATE INDEX oauth_devices_by_age ON oauth_devices (expires_at);
