-- The visibility a new package in the organization takes. Existing
-- organizations keep public, which is what every package was before this.
ALTER TABLE orgs ADD COLUMN IF NOT EXISTS default_visibility TEXT NOT NULL DEFAULT 'public'
  CHECK (default_visibility IN ('public','private'));
