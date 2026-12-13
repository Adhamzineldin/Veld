-- A person is invited to an organization and joins only by accepting.
CREATE TABLE IF NOT EXISTS org_invitations (
  id         TEXT PRIMARY KEY,
  org_id     TEXT NOT NULL REFERENCES orgs(id)  ON DELETE CASCADE,
  invitee_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  role       TEXT NOT NULL CHECK (role IN ('owner','admin','member')),
  invited_by TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  expires_at TIMESTAMPTZ NOT NULL,
  UNIQUE (org_id, invitee_id)
);

CREATE INDEX IF NOT EXISTS org_invitations_invitee_idx ON org_invitations (invitee_id);
