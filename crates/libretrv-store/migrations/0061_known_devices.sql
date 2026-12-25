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

-- The links of the mails about a new device: the SHA-256 of each key. Apart from `password_resets`, whose links a
-- changed password ends: whoever signed in with a stolen password can change it.
CREATE TABLE device_links (
    token_hash BLOB    PRIMARY KEY CHECK (length(token_hash) = 32),
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    expires_at TEXT    NOT NULL
) STRICT, WITHOUT ROWID;
