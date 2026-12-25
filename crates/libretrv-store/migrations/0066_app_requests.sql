-- Schema version 66: players ask for an API app (`crate::app_requests`).

-- Whose app it is, NULL for one an admin registered, and whether the admins vouch for its maker.
ALTER TABLE oauth_apps ADD COLUMN owner_id INTEGER REFERENCES accounts (id);
ALTER TABLE oauth_apps ADD COLUMN verified INTEGER NOT NULL DEFAULT 0 CHECK (verified IN (0, 1));

-- `redirects` and `scopes` are JSON lists of text, as in `oauth_apps`; `answered_by` is the admin, for the admins alone.
CREATE TABLE app_requests (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id  INTEGER NOT NULL REFERENCES accounts (id),
    name        TEXT    NOT NULL,
    about       TEXT    NOT NULL,
    homepage    TEXT,
    redirects   TEXT    NOT NULL,
    scopes      TEXT    NOT NULL,
    public      INTEGER NOT NULL CHECK (public IN (0, 1)),
    created_at  TEXT    NOT NULL,
    state       TEXT    NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'approved', 'refused')),
    reply       TEXT,
    answered_at TEXT,
    answered_by TEXT,
    app_id      INTEGER REFERENCES oauth_apps (id) ON DELETE SET NULL,
    CHECK ((state = 'open') = (answered_at IS NULL))
) STRICT;
CREATE INDEX app_requests_by_account ON app_requests (account_id, id);
CREATE INDEX app_requests_by_app ON app_requests (app_id) WHERE app_id IS NOT NULL;
CREATE UNIQUE INDEX app_requests_open ON app_requests (account_id) WHERE state = 'open';
CREATE INDEX oauth_apps_by_owner ON oauth_apps (owner_id) WHERE owner_id IS NOT NULL;
