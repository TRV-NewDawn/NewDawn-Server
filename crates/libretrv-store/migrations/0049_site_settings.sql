-- Schema version 49: what an admin sets for the account site at run time, kept over a restart: its notice. Any name
-- fits, so that a later setting needs no migration; trvd checks the names (moderation.rs, SiteSetting).
CREATE TABLE site_settings (
    name   TEXT PRIMARY KEY,
    value  TEXT NOT NULL,
    set_at TEXT NOT NULL
) STRICT;
