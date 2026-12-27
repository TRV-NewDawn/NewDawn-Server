-- Schema version 87: a fifth cornerstone slot. SQLite cannot widen a CHECK, so both tables of 0011 are made anew with
-- every row as it was, the slot's CHECK up to 4. Nothing refers to either.

ALTER TABLE cornerstones RENAME TO cornerstones_before;
ALTER TABLE cornerstone_slots RENAME TO cornerstone_slots_before;

CREATE TABLE cornerstones (
    account_id    INTEGER NOT NULL REFERENCES accounts (id),
    revision      INTEGER NOT NULL CHECK (revision > 0),
    voxel_blob    BLOB    NOT NULL,
    fixtures_json TEXT    CHECK (fixtures_json IS NULL OR json_valid(fixtures_json)),
    saved_at      TEXT    NOT NULL,
    slot          INTEGER NOT NULL DEFAULT 0 CHECK (slot BETWEEN 0 AND 4),
    PRIMARY KEY (account_id, revision)
) STRICT;

INSERT INTO cornerstones (account_id, revision, voxel_blob, fixtures_json, saved_at, slot)
    SELECT account_id, revision, voxel_blob, fixtures_json, saved_at, slot FROM cornerstones_before;
-- Its index goes with it.
DROP TABLE cornerstones_before;
CREATE INDEX cornerstones_by_slot ON cornerstones (account_id, slot, revision);

CREATE TABLE cornerstone_slots (
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    slot       INTEGER NOT NULL CHECK (slot BETWEEN 0 AND 4),
    name       TEXT    NOT NULL CHECK (length(name) BETWEEN 1 AND 256),
    PRIMARY KEY (account_id, slot)
) STRICT;

INSERT INTO cornerstone_slots (account_id, slot, name)
    SELECT account_id, slot, name FROM cornerstone_slots_before;
DROP TABLE cornerstone_slots_before;
