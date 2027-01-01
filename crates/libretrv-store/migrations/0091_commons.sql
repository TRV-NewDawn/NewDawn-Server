-- Schema version 91: the Community Chest that stands in every hub. It is one storage for the whole server, with the
-- columns of chest_items (0007): a hub lives for hours, what players leave in its chest must not go with it.
CREATE TABLE commons_items (
    slot      INTEGER PRIMARY KEY CHECK (slot >= 0),
    prefab    TEXT    NOT NULL CHECK (length(prefab) BETWEEN 1 AND 256),
    count     INTEGER NOT NULL CHECK (count >= 1),
    data_json TEXT    CHECK (data_json IS NULL OR json_valid(data_json))
) STRICT;

-- How often an account took something from it on the last game day it did (crafting::game_day).
CREATE TABLE commons_takes (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    day        INTEGER NOT NULL,
    taken      INTEGER NOT NULL CHECK (taken >= 1)
) STRICT;
