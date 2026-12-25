-- Schema version 57: the people who administer the server, who made each ban, mute and trade block, and how many
-- sign-ups came how far.

-- Who may act through the admin panel. `login` is the name its proxy signs them in under, `name` the one the audit
-- log and the panel show. Someone removed keeps the row, so that what they did keeps their name.
CREATE TABLE admins (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    login      TEXT NOT NULL CHECK (length(login) > 0),
    name       TEXT NOT NULL CHECK (length(name) > 0),
    role       TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'moderator', 'event_host', 'read_only')),
    added_at   TEXT NOT NULL,
    removed_at TEXT
) STRICT;

CREATE UNIQUE INDEX admins_by_login ON admins (login) WHERE removed_at IS NULL;

-- An action that waits until a second admin agrees: the request as it will run. One that nobody decided on lapses.
CREATE TABLE admin_approvals (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    asked_by   INTEGER NOT NULL REFERENCES admins (id),
    method     TEXT    NOT NULL,
    params     TEXT    NOT NULL,
    asked_at   TEXT    NOT NULL,
    ends_at    TEXT    NOT NULL,
    decided_at TEXT,
    decided_by INTEGER REFERENCES admins (id),
    agreed     INTEGER CHECK (agreed IN (0, 1)),
    CHECK ((decided_at IS NULL) = (agreed IS NULL))
) STRICT;

-- The person behind an admin's row; NULL when nobody was named, such as trvctl's.
ALTER TABLE audit_log ADD COLUMN admin_id INTEGER REFERENCES admins (id);

-- Who made it, as account_notes names an author; NULL when that is not known.
ALTER TABLE sanctions ADD COLUMN author TEXT;
UPDATE sanctions SET author = (
    SELECT 'uid ' || a.actor_uid FROM audit_log a
    WHERE a.actor_kind = 'admin' AND a.target = 'account:' || sanctions.account_id
      AND a.action IN ('account.ban', 'account.mute', 'account.trade_block', 'session.kick')
      AND (a.note = 'sanction ' || sanctions.id OR a.note LIKE 'sanction ' || sanctions.id || ';%')
    LIMIT 1);

-- How many sign-ups on the web page came how far, by day (UTC): a code mailed, and that code typed back. Numbers
-- alone, nothing of who it was.
CREATE TABLE sign_up_counts (
    day   TEXT    NOT NULL,
    step  TEXT    NOT NULL CHECK (step IN ('started', 'proven')),
    count INTEGER NOT NULL CHECK (count > 0),
    PRIMARY KEY (day, step)
) STRICT, WITHOUT ROWID;
