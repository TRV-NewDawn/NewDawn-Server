-- Schema version 79: who lets the visitors of a world map see where it is (off unless its player says so), and the
-- public links to the map of a world (`crate::maps`). Who has a link's key sees that map, so the key is a secret.
ALTER TABLE accounts ADD COLUMN on_maps INTEGER NOT NULL DEFAULT 0 CHECK (on_maps IN (0, 1));

CREATE TABLE map_links (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    world_id   INTEGER NOT NULL REFERENCES worlds (id) ON DELETE CASCADE,
    link_key   TEXT    NOT NULL UNIQUE,
    created_at TEXT    NOT NULL,
    created_by TEXT    NOT NULL,
    ends_at    TEXT    NOT NULL
) STRICT;
CREATE INDEX map_links_world ON map_links (world_id);
