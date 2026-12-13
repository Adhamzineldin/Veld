-- The date after which a deprecated version is past its sunset. It is advice:
-- the registry never blocks a download because of it.
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS sunset_at TIMESTAMPTZ;
