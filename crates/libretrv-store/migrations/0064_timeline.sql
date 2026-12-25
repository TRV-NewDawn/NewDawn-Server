-- Schema version 64: what the audit log says of one account, by time (`crate::timeline`).
CREATE INDEX audit_log_by_target ON audit_log (target, ts) WHERE target IS NOT NULL;
