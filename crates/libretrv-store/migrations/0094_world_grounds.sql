-- Schema version 94: the ground of a club's world that was brought in from a recording (libretrv_world::laid). One row
-- a world, with the seed its zone grid is laid with and where its players arrive; one row per map column, an encoded
-- column laid in place of the made one. Every column without a row is made as before. A terraform that came with the
-- ground is `imported`: its zone's land is in the columns, while one done later makes its hex anew.

CREATE TABLE world_grounds (
    world_id    INTEGER PRIMARY KEY REFERENCES worlds (id),
    seed        INTEGER NOT NULL CHECK (seed BETWEEN 0 AND 4294967295),
    spawn_x     INTEGER NOT NULL,
    spawn_y     INTEGER NOT NULL,
    spawn_z     INTEGER NOT NULL,
    imported_at TEXT    NOT NULL
) STRICT;

CREATE TABLE world_ground_columns (
    world_id INTEGER NOT NULL REFERENCES worlds (id),
    x        INTEGER NOT NULL,
    z        INTEGER NOT NULL,
    data     BLOB    NOT NULL CHECK (length(data) > 0),
    PRIMARY KEY (world_id, x, z)
) STRICT, WITHOUT ROWID;

ALTER TABLE world_terraforms ADD COLUMN imported INTEGER NOT NULL DEFAULT 0 CHECK (imported IN (0, 1));
