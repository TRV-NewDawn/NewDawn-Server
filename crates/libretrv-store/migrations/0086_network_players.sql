-- Schema version 86: the player of the Network that an account belongs to (`crate::network_players`). The Network gives
-- each server another id for the same player, and says neither its address nor its name.
CREATE TABLE network_players (
    account_id   INTEGER PRIMARY KEY REFERENCES accounts (id),
    player       TEXT    NOT NULL UNIQUE,
    connected_at TEXT    NOT NULL
) STRICT;
