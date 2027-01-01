-- Schema version 90: a PC that an account of the Network was played on, by the mark that its launcher sends: two players
-- who share one are linked. The mark is a hash made for this server alone, and says nothing else of the PC. A row whose
-- last login is older than `admin.address_days` is deleted, like those of `login_addresses`.
CREATE TABLE login_pcs (
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    pc         TEXT    NOT NULL CHECK (length(pc) = 64),
    last_seen  TEXT    NOT NULL,
    PRIMARY KEY (account_id, pc)
) STRICT, WITHOUT ROWID;
CREATE INDEX login_pcs_by_pc ON login_pcs (pc);
