-- Schema version 72: what admins plan for later (`crate::schedule`), and what came of each run. `at` is the time of
-- the first run by the clock of `zone`; `next_at` and the log's times are Unix milliseconds.
CREATE TABLE scheduled_tasks (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT    NOT NULL CHECK (name <> ''),
    method     TEXT    NOT NULL,
    params     TEXT    NOT NULL,
    at         TEXT    NOT NULL,
    zone       TEXT    NOT NULL,
    repeat     TEXT    NOT NULL CHECK (repeat IN ('once', 'daily', 'weekly')),
    paused     INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    -- NULL while it is paused and once it is over.
    next_at    INTEGER,
    -- Who saved it last, whose rights it runs with: a person, or without one a user of the host.
    author_id  INTEGER REFERENCES admins (id),
    author_uid INTEGER NOT NULL
) STRICT;
CREATE INDEX scheduled_tasks_due ON scheduled_tasks (next_at) WHERE next_at IS NOT NULL;

-- A line outlives its task, so it has the task's name and method.
CREATE TABLE schedule_runs (
    id      INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL,
    name    TEXT    NOT NULL,
    method  TEXT    NOT NULL,
    due_at  INTEGER NOT NULL,
    outcome TEXT    NOT NULL CHECK (outcome IN ('unknown', 'ran', 'waiting', 'failed', 'skipped')),
    why     TEXT    NOT NULL DEFAULT ''
) STRICT;
