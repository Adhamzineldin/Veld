-- Versions published before package_dependencies existed have their dependency
-- edges only in the manifest JSON. Index them once. A manifest that is not JSON,
-- or whose dependencies are not an object, has no edges to index: it is skipped,
-- and it must never stop start-up. A version that already has edges is left
-- alone, so running this again adds nothing.
DO $$
DECLARE
  r RECORD;
BEGIN
  FOR r IN
    SELECT v.id, v.manifest FROM package_versions v
    WHERE NOT EXISTS (SELECT 1 FROM package_dependencies d WHERE d.version_id = v.id)
  LOOP
    BEGIN
      INSERT INTO package_dependencies (version_id, dependency, range)
      SELECT r.id, e.key, e.value
      FROM jsonb_each_text(r.manifest::jsonb -> 'dependencies') AS e(key, value)
      ON CONFLICT DO NOTHING;
    EXCEPTION WHEN others THEN
      NULL;
    END;
  END LOOP;
END $$;
