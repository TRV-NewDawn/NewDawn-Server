-- Schema version 83: the language that a player picked on the website, which the mails to it come in too.
CREATE TABLE account_languages (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    language   TEXT    NOT NULL CHECK (length(language) BETWEEN 2 AND 8)
) STRICT;
