-- Schema version 60: what happened, by id (`crate::events`): for a player's own security history, for the staff's
-- alerts and for anyone. Who may read a row is its kind's (`crate::events::EventKind`), not the row's.
-- `account_id` is whom it happened to; `details` holds no name, account, address or email address, so that erasing an
-- account leaves nothing of it here.
CREATE TABLE events (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT    NOT NULL,
    at         TEXT    NOT NULL,
    account_id INTEGER REFERENCES accounts (id),
    details    TEXT    NOT NULL CHECK (json_valid(details) AND length(details) <= 1000)
) STRICT;
CREATE INDEX events_by_account ON events (account_id, id) WHERE account_id IS NOT NULL;
CREATE INDEX events_by_kind ON events (kind, at);
