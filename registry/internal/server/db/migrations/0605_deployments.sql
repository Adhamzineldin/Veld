-- Which version of a package runs in each environment, as recorded by CI.
-- One row per package and environment: recording again replaces the row.
CREATE TABLE IF NOT EXISTS deployments (
  package_id  TEXT NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
  environment TEXT NOT NULL CHECK (environment ~ '^[a-z0-9][a-z0-9-]{0,31}$'),
  version_id  TEXT NOT NULL REFERENCES package_versions(id) ON DELETE CASCADE,
  recorded_by TEXT REFERENCES users(id),
  recorded_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  PRIMARY KEY (package_id, environment)
);
