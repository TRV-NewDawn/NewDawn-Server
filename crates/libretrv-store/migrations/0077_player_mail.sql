-- Schema version 77: the news that admins mail to the players who agreed to it (`crate::mailings`). Without a row a
-- player never agreed.
CREATE TABLE news_agreements (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    -- NULL once they took it back.
    agreed_at  TEXT,
    -- What the links in the mails end it with; the same for good, so that an old mail's link works too.
    stop_key   TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE mailings (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    title      TEXT NOT NULL CHECK (title <> ''),
    text       TEXT NOT NULL CHECK (text <> ''),
    created_at TEXT NOT NULL,
    created_by TEXT NOT NULL,
    stopped_at TEXT
) STRICT;

-- Who a mailing goes to, never at which address: that is read as each mail goes out.
CREATE TABLE mailing_receivers (
    mailing_id INTEGER NOT NULL REFERENCES mailings (id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    -- 'left': they took their agreement back, or the mailing was stopped before their turn.
    outcome    TEXT    NOT NULL DEFAULT 'waiting' CHECK (outcome IN ('waiting', 'sent', 'failed', 'left')),
    tries      INTEGER NOT NULL DEFAULT 0,
    done_at    TEXT,
    PRIMARY KEY (mailing_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX mailing_receivers_by_account ON mailing_receivers (account_id);
CREATE INDEX mailing_receivers_sent ON mailing_receivers (done_at) WHERE outcome = 'sent';
