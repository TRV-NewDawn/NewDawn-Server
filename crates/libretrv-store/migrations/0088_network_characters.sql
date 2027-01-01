-- Schema version 88: a player of the Network may have several accounts here, each a character of its own. SQLite cannot
-- drop a UNIQUE, so the table of 0086 is made anew with every row as it was. Nothing refers to it.

ALTER TABLE network_players RENAME TO network_players_before;

CREATE TABLE network_players (
    account_id   INTEGER PRIMARY KEY REFERENCES accounts (id),
    player       TEXT    NOT NULL,
    connected_at TEXT    NOT NULL
) STRICT;

INSERT INTO network_players (account_id, player, connected_at)
    SELECT account_id, player, connected_at FROM network_players_before;
DROP TABLE network_players_before;
CREATE INDEX network_players_by_player ON network_players (player);
