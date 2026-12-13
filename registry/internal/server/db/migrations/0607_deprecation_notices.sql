-- One row per e-mail about a deprecation that was claimed for a user: the
-- deprecated version of a package and the exact deprecation message. The row
-- is what makes "once per deprecation" hold when the same deprecation is sent
-- again or two requests race. A different message is a new deprecation.
CREATE TABLE IF NOT EXISTS deprecation_notices (
  user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  package_id TEXT NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
  version    TEXT NOT NULL,
  message    TEXT NOT NULL,
  claimed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  PRIMARY KEY (user_id, package_id, version, message)
);
