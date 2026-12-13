-- Reference counts for content-addressed tarballs look up versions by tarball_key.
CREATE INDEX IF NOT EXISTS package_versions_tarball_key ON package_versions(tarball_key);
