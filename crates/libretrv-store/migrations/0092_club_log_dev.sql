-- Schema version 92: whether a developer did what an entry of a club's log tells, or an admin over the panel (actor 0).
-- It is kept with the entry: who is made or unmade a developer later changes nothing that was logged.
ALTER TABLE club_log ADD COLUMN dev INTEGER NOT NULL DEFAULT 0 CHECK (dev IN (0, 1));
