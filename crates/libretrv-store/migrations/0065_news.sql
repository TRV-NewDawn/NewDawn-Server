-- Schema version 65: the news and patch notes an admin writes for the website and the launcher (`crate::news`).
-- `text` is plain text with the few marks of the site's own pages. A number is never used again, as feed readers
-- know a post by it.
CREATE TABLE news (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT    NOT NULL CHECK (kind IN ('news', 'patch_notes')),
    title      TEXT    NOT NULL CHECK (title <> ''),
    text       TEXT    NOT NULL CHECK (text <> ''),
    posted_at  INTEGER NOT NULL,
    changed_at INTEGER
) STRICT;
