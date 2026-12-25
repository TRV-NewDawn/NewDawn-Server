-- Schema version 73: a player's own invite link (`crate::invites`) and what its friends brought. `token` signs nobody in
-- and is shown to its player each time; `paid` counts the rewards, those for friends erased since too.
CREATE TABLE invite_links (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    token      TEXT    NOT NULL UNIQUE,
    created_at TEXT    NOT NULL,
    paid       INTEGER NOT NULL DEFAULT 0 CHECK (paid >= 0)
) STRICT;

-- For an account that a link brought: `open` until its inviter is rewarded (`paid`) or it shares an address with the
-- inviter or another of its friends (`shared`). NULL for one that an admin's code brought, which pays nothing.
ALTER TABLE referrals ADD COLUMN link_state TEXT CHECK (link_state IN ('open', 'paid', 'shared'));
ALTER TABLE referrals ADD COLUMN rewarded_at TEXT;
CREATE INDEX referrals_open ON referrals (account_id) WHERE link_state = 'open';
