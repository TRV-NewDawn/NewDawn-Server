-- Schema version 63: what the Marketplace asked for each item on each day (`crate::market`), for the website's price
-- history. `day` is Unix days in UTC, `lowest` the day's lowest price of one, `mean` the mean of the `looks` taken, and
-- `listings` and `count` the most there were at one look. Who sells is not in it, and the store bounds its rows.
CREATE TABLE market_days (
    prefab   TEXT    NOT NULL,
    currency TEXT    NOT NULL,
    day      INTEGER NOT NULL,
    lowest   REAL    NOT NULL,
    mean     REAL    NOT NULL,
    looks    INTEGER NOT NULL CHECK (looks >= 1),
    listings INTEGER NOT NULL,
    count    INTEGER NOT NULL,
    PRIMARY KEY (prefab, currency, day)
) STRICT, WITHOUT ROWID;
CREATE INDEX market_days_by_day ON market_days (day);
