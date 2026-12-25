-- Schema version 56: the names an account gave up, each until when it had it. For a while nobody else
-- gets one, and its player waits before it renames itself on the account page (`on_page`) again.
CREATE TABLE past_names (
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    name       TEXT    NOT NULL,
    until      TEXT    NOT NULL,
    on_page    INTEGER NOT NULL CHECK (on_page IN (0, 1))
) STRICT;

CREATE INDEX past_names_by_name ON past_names (lower(name));
CREATE INDEX past_names_by_account ON past_names (account_id);
