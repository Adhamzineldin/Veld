-- The dependency edges of each published version, indexed by the package they
-- point at, so that "who depends on @org/name" is one lookup. A dependency
-- need not be a published package, so dependency is not a foreign key.
CREATE TABLE IF NOT EXISTS package_dependencies (
  version_id TEXT NOT NULL REFERENCES package_versions(id) ON DELETE CASCADE,
  dependency TEXT NOT NULL,
  range      TEXT NOT NULL,
  PRIMARY KEY (version_id, dependency)
);
CREATE INDEX IF NOT EXISTS package_dependencies_dependency ON package_dependencies (dependency);
