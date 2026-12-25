-- Schema version 66: finds who moved money on a day (`crate::money_watch`).
CREATE INDEX wallet_ledger_by_at ON wallet_ledger (at);
