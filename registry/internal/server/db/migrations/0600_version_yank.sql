-- A yanked version stays downloadable by its exact number (lockfiles) and is
-- hidden from new resolution. yanked_at NULL means not yanked.
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS yanked_at   TIMESTAMPTZ;
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS yank_reason TEXT NOT NULL DEFAULT '';
