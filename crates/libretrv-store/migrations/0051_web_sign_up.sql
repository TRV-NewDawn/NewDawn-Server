-- Schema version 51: the email address of an account that signed up on the account page, once its owner typed the
-- code mailed to it; one account an address, without regard to case.
CREATE TABLE account_emails (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    email      TEXT NOT NULL UNIQUE COLLATE NOCASE,
    proven_at  TEXT NOT NULL
) STRICT;

-- The secrets of the site settings: the mail server's password and the human check's secret key. Apart from
-- site_settings, so that nothing that lists the settings reads them; trvd checks the names (moderation.rs, SiteSecret).
CREATE TABLE site_secrets (
    name   TEXT PRIMARY KEY,
    value  TEXT NOT NULL,
    set_at TEXT NOT NULL
) STRICT;
