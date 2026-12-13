-- A package is a service when its veld-package.toml has a [service] table; the
-- kind is 'unknown' otherwise, and for every version published before this file.
-- consumes is a JSON array of the @org/name services the service calls.
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS kind     TEXT NOT NULL DEFAULT 'unknown'
  CHECK (kind IN ('unknown','service'));
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS consumes TEXT NOT NULL DEFAULT '[]';
