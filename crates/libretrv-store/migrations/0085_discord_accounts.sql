-- Schema version 85: the Discord account that a player connected on the account page (`crate::discord_accounts`). Discord
-- itself said who it is; no token of its is kept.
CREATE TABLE discord_accounts (
    account_id   INTEGER PRIMARY KEY REFERENCES accounts (id),
    discord_id   TEXT    NOT NULL UNIQUE,
    name         TEXT    NOT NULL,
    connected_at TEXT    NOT NULL
) STRICT;
