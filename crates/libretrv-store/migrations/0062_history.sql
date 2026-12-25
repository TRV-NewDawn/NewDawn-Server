-- Schema version 62: numbers over time for the admin panel's charts (`crate::history`). None of it names a player.

-- Players in the game and how busy the busiest thread was, looked at once a minute, in steps of `span` seconds that
-- start at the Unix time `at`. `players` and `busy` are sums over `samples`; busy is in hundredths of a percent.
CREATE TABLE load_samples (
    span        INTEGER NOT NULL CHECK (span IN (300, 3600)),
    at          INTEGER NOT NULL,
    samples     INTEGER NOT NULL,
    players     INTEGER NOT NULL,
    players_max INTEGER NOT NULL,
    busy        INTEGER NOT NULL,
    busy_max    INTEGER NOT NULL,
    PRIMARY KEY (span, at)
) STRICT, WITHOUT ROWID;

-- How many accounts came into the game on each UTC day (YYYY-MM-DD), and how many of them had joined before that day.
CREATE TABLE player_days (
    day       TEXT    PRIMARY KEY,
    players   INTEGER NOT NULL,
    came_back INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- What came to and went from the accounts on each UTC day: credits (TWC) and cubits (TWP) by the wallet ledger's reason,
-- and flux (FLUX) by the item ledger's source.
CREATE TABLE money_days (
    day      TEXT    NOT NULL,
    currency TEXT    NOT NULL CHECK (currency IN ('TWC', 'TWP', 'FLUX')),
    reason   TEXT    NOT NULL,
    came     INTEGER NOT NULL,
    went     INTEGER NOT NULL,
    PRIMARY KEY (day, currency, reason)
) STRICT, WITHOUT ROWID;

INSERT INTO money_days (day, currency, reason, came, went)
SELECT substr(l.at, 1, 10), l.currency, l.reason, sum(max(l.delta, 0)), sum(max(-l.delta, 0))
FROM wallet_ledger l JOIN accounts a ON a.id = l.account_id
WHERE a.glyph_account_id NOT LIKE 'bench:%'
GROUP BY 1, 2, 3;

INSERT INTO money_days (day, currency, reason, came, went)
SELECT substr(l.at, 1, 10), 'FLUX', l.source, sum(max(l.delta, 0)), sum(max(-l.delta, 0))
FROM item_ledger l JOIN accounts a ON a.id = l.account_id
WHERE l.prefab = 'item/crafting/flux' AND a.glyph_account_id NOT LIKE 'bench:%'
GROUP BY 1, 2, 3;
