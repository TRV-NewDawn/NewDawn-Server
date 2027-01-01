-- Schema version 89: the update log that launchers show (`crate::updates`). `changes` is a JSON object: the kinds of
-- changes in the owner's words, each with its lines.
CREATE TABLE updates (
    part    TEXT    NOT NULL CHECK (part IN ('game', 'launcher', 'server')),
    version TEXT    NOT NULL CHECK (version <> ''),
    title   TEXT    NOT NULL,
    at      INTEGER NOT NULL,
    changes TEXT    NOT NULL,
    PRIMARY KEY (part, version)
) STRICT, WITHOUT ROWID;
