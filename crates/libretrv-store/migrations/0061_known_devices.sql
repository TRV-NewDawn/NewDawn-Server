-- Schema version 61: from which devices each account signed in (`crate::known_devices`): the SHA-256 of a browser's
-- cookie, or of the account's id and an address, which goes with the addresses of `login_addresses`.
-- `accounts.devices_since` is when its first was noted: only later ones are news.
ALTER TABLE accounts ADD COLUMN devices_since TEXT;
CREATE TABLE known_devices (
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    mark       BLOB    NOT NULL CHECK (length(mark) = 32),
    by_address INTEGER NOT NULL CHECK (by_address IN (0, 1)),
    first_seen TEXT    NOT NULL,
    last_seen  TEXT    NOT NULL,
    PRIMARY KEY (account_id, mark)
) STRICT, WITHOUT ROWID;

-- The sign-ins from new devices that an account with an address was mailed about, each with the SHA-256 of its link's
-- key once the mail went out. Apart from `password_resets`, whose links a changed password ends: whoever signed in with
-- a stolen password can change it. The link undoes what devices first seen from `since` on changed, and puts the address
-- `email` back (`crate::known_devices`).
CREATE TABLE device_links (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    token_hash BLOB    UNIQUE CHECK (length(token_hash) = 32),
    since      TEXT    NOT NULL,
    email      TEXT    NOT NULL,
    expires_at TEXT    NOT NULL
) STRICT;
CREATE INDEX device_links_by_account ON device_links (account_id);

-- When the device was first seen that set the address, the second step and the recovery codes; NULL when no player's
-- device did, or before this version.
ALTER TABLE account_emails ADD COLUMN set_from TEXT;
ALTER TABLE two_factor ADD COLUMN set_from TEXT;
ALTER TABLE two_factor ADD COLUMN codes_from TEXT;
