-- The publish tool's breaking-change check (veld diff) for a service version,
-- and the per-operation signatures it sent. The registry stores these; it never
-- computes them. 'not_checked' is the state of every version with no check.
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS check_status   TEXT NOT NULL DEFAULT 'not_checked'
  CHECK (check_status IN ('not_checked','passed','breaking','bump_required'));
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS check_breaking BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS check_previous TEXT NOT NULL DEFAULT '';
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS signatures     TEXT NOT NULL DEFAULT '{}';
