-- Schema version 75: what a code for `openid` (`crate::oauth`) carries on to its id_token: the app's own `nonce`, and
-- when the player signed in on the website.
ALTER TABLE oauth_tokens ADD COLUMN nonce TEXT;
ALTER TABLE oauth_tokens ADD COLUMN signed_in_at TEXT;
