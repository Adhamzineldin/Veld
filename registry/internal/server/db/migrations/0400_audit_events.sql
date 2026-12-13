-- Audit log (G-14). The application only inserts into this table; rows are
-- never updated or deleted. There are no foreign keys on purpose: a history
-- row must outlive the user, org or package it names.
CREATE TABLE IF NOT EXISTS audit_events (
  id         BIGSERIAL PRIMARY KEY,
  created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  actor_id   TEXT NOT NULL DEFAULT '',
  org_id     TEXT,                 -- NULL for account-level events (2FA, personal tokens)
  action     TEXT NOT NULL,
  target     TEXT NOT NULL DEFAULT '',
  ip         TEXT NOT NULL DEFAULT '',
  detail     JSONB NOT NULL DEFAULT '{}'::jsonb
);

CREATE INDEX IF NOT EXISTS audit_events_org_idx ON audit_events (org_id, id DESC);
