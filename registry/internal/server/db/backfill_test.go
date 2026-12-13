package db

import (
	"database/sql"
	"testing"
)

// edgesOf counts the dependency rows of one version.
func edgesOf(t *testing.T, c *sql.DB, versionID string) int {
	t.Helper()
	var n int
	if err := c.QueryRow(`SELECT COUNT(*) FROM package_dependencies WHERE version_id = $1`, versionID).Scan(&n); err != nil {
		t.Fatal(err)
	}
	return n
}

// TestBackfillIndexesLegacyManifestsOnly covers versions published before the
// edge table: a JSON manifest's dependencies are indexed, a manifest that is not
// JSON is skipped without stopping the migration, and a rerun adds nothing.
func TestBackfillIndexesLegacyManifestsOnly(t *testing.T) {
	dsn := migrateTestDSN(t)
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("open fresh database: %v", err)
	}
	t.Cleanup(func() { _ = d.Close() })
	c := inspectDB(t, dsn)
	steps := []string{
		`INSERT INTO users(id, email, username, password_hash) VALUES ('u1','a@example.test','alice','h')`,
		`INSERT INTO orgs(id, name) VALUES ('o1','acme')`,
		`INSERT INTO packages(id, org_id, name) VALUES ('p1','o1','app')`,
		`INSERT INTO package_versions(id, package_id, version, tarball_key, tarball_sha, manifest) VALUES
		  ('v-json','p1','1.0.0','k1','s1','{"name":"@acme/app","dependencies":{"@acme/lib":"^1.0"}}'),
		  ('v-bad','p1','1.1.0','k2','s2','not json at all'),
		  ('v-none','p1','1.2.0','k3','s3','{"name":"@acme/app"}')`,
	}
	for _, s := range steps {
		if _, err := c.Exec(s); err != nil {
			t.Fatalf("seed %q: %v", s, err)
		}
	}
	// The embedded migrations ran on the empty schema; the legacy rows came after,
	// so the backfill is applied to them exactly as start-up would have applied it.
	sqlText, err := migrationFiles.ReadFile("migrations/0606_backfill_dependencies.sql")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := c.Exec(string(sqlText)); err != nil {
		t.Fatalf("backfill: %v", err)
	}
	if n := edgesOf(t, c, "v-json"); n != 1 {
		t.Fatalf("v-json has %d edges, want 1", n)
	}
	if n := edgesOf(t, c, "v-bad"); n != 0 {
		t.Fatalf("v-bad (not JSON) has %d edges, want 0", n)
	}
	if n := edgesOf(t, c, "v-none"); n != 0 {
		t.Fatalf("v-none (no dependencies) has %d edges, want 0", n)
	}
	if _, err := c.Exec(string(sqlText)); err != nil {
		t.Fatalf("second backfill run: %v", err)
	}
	if n := edgesOf(t, c, "v-json"); n != 1 {
		t.Fatalf("after a rerun v-json has %d edges, want 1", n)
	}
}
