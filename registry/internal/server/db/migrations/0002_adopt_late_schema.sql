-- Brings a database created before numbered migrations (adopted at 0001
-- without running it) up to the schema 0001 builds on a fresh database. Every
-- statement is idempotent, so it is a no-op on a database that already has
-- these objects. It also retries the case-insensitive unique indexes that
-- 0001 skips silently when case-duplicate accounts exist.
ALTER TABLE tokens ADD COLUMN IF NOT EXISTS parent_token_id TEXT REFERENCES tokens(id) ON DELETE CASCADE;
CREATE INDEX IF NOT EXISTS tokens_parent_token_id ON tokens(parent_token_id);
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ;

-- Refuse with a clear message instead of leaving the upgrade half done. The
-- whole file rolls back, so nothing above is kept either.
DO $$
DECLARE
  dup_email    BIGINT;
  dup_username BIGINT;
BEGIN
  SELECT count(*) INTO dup_email FROM (
    SELECT 1 FROM users GROUP BY lower(email) HAVING count(*) > 1) d;
  SELECT count(*) INTO dup_username FROM (
    SELECT 1 FROM users GROUP BY lower(username) HAVING count(*) > 1) d;
  IF dup_email > 0 OR dup_username > 0 THEN
    RAISE EXCEPTION 'migration 0002: accounts differ only by letter case (% email group(s), % username group(s)); merge or rename them, then start again. Find them with: SELECT lower(email), count(*) FROM users GROUP BY 1 HAVING count(*) > 1; (same for username)',
      dup_email, dup_username;
  END IF;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS users_email_lower ON users (lower(email));
CREATE UNIQUE INDEX IF NOT EXISTS users_username_lower ON users (lower(username));
