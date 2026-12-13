CREATE TABLE IF NOT EXISTS users (
  id                   TEXT PRIMARY KEY,
  email                TEXT UNIQUE NOT NULL,
  username             TEXT UNIQUE NOT NULL,
  password_hash        TEXT NOT NULL,
  email_verified       BOOLEAN NOT NULL DEFAULT false,
  totp_enabled         BOOLEAN NOT NULL DEFAULT false,
  totp_secret          TEXT NOT NULL DEFAULT '',
  pending_totp_secret  TEXT NOT NULL DEFAULT '',
  created_at           TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS orgs (
  id           TEXT PRIMARY KEY,
  name         TEXT UNIQUE NOT NULL,
  display_name TEXT NOT NULL DEFAULT '',
  description  TEXT NOT NULL DEFAULT '',
  created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS org_members (
  org_id  TEXT NOT NULL REFERENCES orgs(id)  ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  role    TEXT NOT NULL CHECK (role IN ('owner','admin','member')),
  PRIMARY KEY (org_id, user_id)
);

CREATE TABLE IF NOT EXISTS packages (
  id          TEXT PRIMARY KEY,
  org_id      TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  visibility  TEXT NOT NULL DEFAULT 'public' CHECK (visibility IN ('public','private')),
  created_by  TEXT REFERENCES users(id),
  created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  UNIQUE (org_id, name)
);

CREATE TABLE IF NOT EXISTS package_versions (
  id           TEXT PRIMARY KEY,
  package_id   TEXT NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
  version      TEXT NOT NULL,
  tarball_key  TEXT NOT NULL,
  tarball_sha  TEXT NOT NULL,
  tarball_size BIGINT NOT NULL DEFAULT 0,
  manifest     TEXT NOT NULL DEFAULT '{}',
  deprecated   TEXT,
  published_by TEXT REFERENCES users(id),
  published_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  UNIQUE (package_id, version)
);

CREATE TABLE IF NOT EXISTS tokens (
  id          TEXT PRIMARY KEY,
  user_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  org_id      TEXT REFERENCES orgs(id) ON DELETE SET NULL,
  name        TEXT NOT NULL,
  token_hash  TEXT UNIQUE NOT NULL,
  scopes      TEXT NOT NULL DEFAULT '["read"]',
  expires_at  TIMESTAMPTZ,
  last_used   TIMESTAMPTZ,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_packages_org  ON packages(org_id);
CREATE INDEX IF NOT EXISTS idx_versions_pkg  ON package_versions(package_id);
CREATE INDEX IF NOT EXISTS idx_tokens_user   ON tokens(user_id);

CREATE TABLE IF NOT EXISTS email_verification_tokens (
  token      TEXT PRIMARY KEY,
  user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at TIMESTAMPTZ NOT NULL
);

-- Migrations for existing tables (safe to re-run)
ALTER TABLE users ADD COLUMN IF NOT EXISTS email_verified      BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE users ADD COLUMN IF NOT EXISTS totp_enabled        BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE users ADD COLUMN IF NOT EXISTS totp_secret         TEXT NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN IF NOT EXISTS pending_totp_secret TEXT NOT NULL DEFAULT '';
ALTER TABLE tokens ADD COLUMN IF NOT EXISTS parent_token_id TEXT REFERENCES tokens(id) ON DELETE CASCADE;
CREATE INDEX IF NOT EXISTS tokens_parent_token_id ON tokens(parent_token_id);
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ;

-- Emails and usernames are unique regardless of case. The indexes are only
-- created when existing data has no case-duplicates, so an older database
-- with such accounts still starts (those accounts keep working).
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM users GROUP BY lower(email) HAVING count(*) > 1) THEN
    CREATE UNIQUE INDEX IF NOT EXISTS users_email_lower ON users (lower(email));
  END IF;
  IF NOT EXISTS (SELECT 1 FROM users GROUP BY lower(username) HAVING count(*) > 1) THEN
    CREATE UNIQUE INDEX IF NOT EXISTS users_username_lower ON users (lower(username));
  END IF;
END $$;
