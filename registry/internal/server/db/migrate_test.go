package db

import (
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"fmt"
	"net/url"
	"os"
	"regexp"
	"strings"
	"sync"
	"testing"
	"testing/fstest"
	"time"

	_ "github.com/lib/pq"
)

// The PostgreSQL tests skip unless VELD_TEST_DSN names a server whose role can
// create databases. Each test gets its own database, named after
// VELD_TEST_DB_PREFIX (default "veld_test_") and dropped at the end.
const (
	migrateDSNEnv    = "VELD_TEST_DSN"
	migratePrefixEnv = "VELD_TEST_DB_PREFIX"
	migrateDefPrefix = "veld_test_"
)

var safePrefix = regexp.MustCompile(`^[a-z][a-z0-9_]{0,30}$`)

// migrateTestDSN creates an empty database for one test and returns its DSN.
func migrateTestDSN(t *testing.T) string {
	t.Helper()
	admin := os.Getenv(migrateDSNEnv)
	if admin == "" {
		t.Skipf("%s is not set: skipping the PostgreSQL test", migrateDSNEnv)
	}
	prefix := os.Getenv(migratePrefixEnv)
	if prefix == "" {
		prefix = migrateDefPrefix
	}
	if !safePrefix.MatchString(prefix) {
		t.Fatalf("%s: invalid prefix %q", migratePrefixEnv, prefix)
	}
	suffix := make([]byte, 8)
	if _, err := rand.Read(suffix); err != nil {
		t.Fatal(err)
	}
	name := prefix + hex.EncodeToString(suffix)
	u, err := url.Parse(admin)
	if err != nil {
		t.Fatalf("%s: %v", migrateDSNEnv, err)
	}
	raw, err := sql.Open("postgres", admin)
	if err != nil {
		t.Fatal(err)
	}
	defer raw.Close()
	if _, err := raw.Exec(`CREATE DATABASE "` + name + `"`); err != nil {
		t.Fatalf("create test database: %v", err)
	}
	t.Cleanup(func() {
		c, err := sql.Open("postgres", admin)
		if err != nil {
			t.Errorf("drop test database %s: %v", name, err)
			return
		}
		defer c.Close()
		if _, err := c.Exec(`DROP DATABASE IF EXISTS "` + name + `" WITH (FORCE)`); err != nil {
			t.Errorf("drop test database %s: %v", name, err)
		}
	})
	u.Path = "/" + name
	return u.String()
}

// inspectDB returns a connection to the test database for direct checks. It
// is closed before the database is dropped.
func inspectDB(t *testing.T, dsn string) *sql.DB {
	t.Helper()
	c, err := sql.Open("postgres", dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return c
}

type ledgerRow struct {
	version int
	name    string
}

func readLedger(t *testing.T, c *sql.DB) []ledgerRow {
	t.Helper()
	rows, err := c.Query(`SELECT version, name FROM schema_migrations ORDER BY version`)
	if err != nil {
		t.Fatalf("read schema_migrations: %v", err)
	}
	defer rows.Close()
	var out []ledgerRow
	for rows.Next() {
		var r ledgerRow
		if err := rows.Scan(&r.version, &r.name); err != nil {
			t.Fatal(err)
		}
		out = append(out, r)
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	return out
}

func tableExists(t *testing.T, c *sql.DB, name string) bool {
	t.Helper()
	var reg sql.NullString
	if err := c.QueryRow(`SELECT to_regclass($1)::text`, name).Scan(&reg); err != nil {
		t.Fatal(err)
	}
	return reg.Valid
}

func openEmbedded(dsn string) (*DB, error) {
	return openWith(dsn, migrationFiles, "migrations")
}

func TestMigrateFreshDatabase(t *testing.T) {
	dsn := migrateTestDSN(t)
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("open fresh database: %v", err)
	}
	t.Cleanup(func() { _ = d.Close() })
	c := inspectDB(t, dsn)
	want := embeddedLedger(t)
	if got := readLedger(t, c); fmt.Sprint(got) != fmt.Sprint(want) {
		t.Fatalf("ledger = %v, want %v", got, want)
	}
	if !tableExists(t, c, "users") || !tableExists(t, c, "package_versions") {
		t.Fatal("initial schema tables were not created")
	}
}

func TestMigrateAdoptsLegacySchema(t *testing.T) {
	dsn := migrateTestDSN(t)
	c := inspectDB(t, dsn)
	if _, err := c.Exec(legacySchema); err != nil {
		t.Fatalf("create pre-migration schema: %v", err)
	}
	if _, err := c.Exec(`INSERT INTO users(id, email, username, password_hash)
		VALUES ('u1', 'alice@example.test', 'alice', 'hash-1')`); err != nil {
		t.Fatal(err)
	}
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("adopt legacy database: %v", err)
	}
	t.Cleanup(func() { _ = d.Close() })
	if got := readLedger(t, c); fmt.Sprint(got) != fmt.Sprint(embeddedLedger(t)) {
		t.Fatalf("ledger after adoption = %v, want every embedded migration", got)
	}
	var hash, username string
	if err := c.QueryRow(`SELECT password_hash, username FROM users WHERE id = 'u1'`).Scan(&hash, &username); err != nil {
		t.Fatalf("legacy row lost: %v", err)
	}
	if hash != "hash-1" || username != "alice" {
		t.Fatalf("legacy row changed: hash=%q username=%q", hash, username)
	}
}

func TestMigrateSecondStartIsNoop(t *testing.T) {
	dsn := migrateTestDSN(t)
	first, err := openEmbedded(dsn)
	if err != nil {
		t.Fatal(err)
	}
	_ = first.Close()
	c := inspectDB(t, dsn)
	var before time.Time
	if err := c.QueryRow(`SELECT applied_at FROM schema_migrations WHERE version = 1`).Scan(&before); err != nil {
		t.Fatal(err)
	}
	second, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("second start: %v", err)
	}
	t.Cleanup(func() { _ = second.Close() })
	after := readLedger(t, c)
	if fmt.Sprint(after) != fmt.Sprint(embeddedLedger(t)) {
		t.Fatalf("ledger changed on second start: %v", after)
	}
	var stamp time.Time
	if err := c.QueryRow(`SELECT applied_at FROM schema_migrations WHERE version = 1`).Scan(&stamp); err != nil {
		t.Fatal(err)
	}
	if !stamp.Equal(before) {
		t.Fatalf("version 1 was applied again: %v -> %v", before, stamp)
	}
}

func TestMigrateConcurrentStartsSucceed(t *testing.T) {
	dsn := migrateTestDSN(t)
	const starts = 6
	var wg sync.WaitGroup
	errs := make(chan error, starts)
	for i := 0; i < starts; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			d, err := openEmbedded(dsn)
			if err != nil {
				errs <- err
				return
			}
			errs <- d.Close()
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatalf("concurrent start: %v", err)
		}
	}
	c := inspectDB(t, dsn)
	if got := readLedger(t, c); fmt.Sprint(got) != fmt.Sprint(embeddedLedger(t)) {
		t.Fatalf("ledger after concurrent starts = %v", got)
	}
}

func TestMigrateBrokenFileAbortsStart(t *testing.T) {
	dsn := migrateTestDSN(t)
	fsys := fstest.MapFS{
		"0001_base.sql":   {Data: []byte("CREATE TABLE base_t (id INT);")},
		"0002_broken.sql": {Data: []byte("CREATE TABLE broken_t (id INT); THIS IS NOT SQL;")},
		"0003_later.sql":  {Data: []byte("CREATE TABLE later_t (id INT);")},
	}
	d, err := openWith(dsn, fsys, ".")
	if err == nil {
		_ = d.Close()
		t.Fatal("start-up succeeded with a broken migration")
	}
	if !strings.Contains(err.Error(), "0002_broken.sql") {
		t.Fatalf("error does not name the broken file: %v", err)
	}
	c := inspectDB(t, dsn)
	if got := readLedger(t, c); fmt.Sprint(got) != fmt.Sprint([]ledgerRow{{1, "base"}}) {
		t.Fatalf("ledger = %v, want only the migration before the broken one", got)
	}
	if !tableExists(t, c, "base_t") {
		t.Fatal("migration 0001 was not kept")
	}
	if tableExists(t, c, "broken_t") || tableExists(t, c, "later_t") {
		t.Fatal("a failed migration or a later one left tables behind")
	}
}

func TestLoadMigrationsRules(t *testing.T) {
	cases := []struct {
		name    string
		files   []string
		want    []int
		wantErr string
	}{
		{"sorted with gaps", []string{"0001_a.sql", "0005_b.sql", "0002_c.sql"}, []int{1, 2, 5}, ""},
		{"must start at 0001", []string{"0002_x.sql"}, nil, "must start with 0001"},
		{"empty set", nil, nil, "must start with 0001"},
		{"bad name", []string{"0001_a.sql", "init.sql"}, nil, "NNNN_name.sql"},
		{"upper case name", []string{"0001_Bad.sql"}, nil, "NNNN_name.sql"},
		{"duplicate number", []string{"0001_a.sql", "0001_b.sql"}, nil, "share number"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			fsys := fstest.MapFS{}
			for _, f := range tc.files {
				fsys[f] = &fstest.MapFile{Data: []byte("SELECT 1;")}
			}
			migs, err := loadMigrations(fsys, ".")
			if tc.wantErr != "" {
				if err == nil || !strings.Contains(err.Error(), tc.wantErr) {
					t.Fatalf("error = %v, want it to contain %q", err, tc.wantErr)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			var got []int
			for _, m := range migs {
				got = append(got, m.version)
			}
			if fmt.Sprint(got) != fmt.Sprint(tc.want) {
				t.Fatalf("versions = %v, want %v", got, tc.want)
			}
		})
	}
}

func TestEmbeddedMigrationsStartAtBaseline(t *testing.T) {
	migs, err := loadMigrations(migrationFiles, "migrations")
	if err != nil {
		t.Fatal(err)
	}
	if len(migs) == 0 || migs[0].version != baselineVersion || migs[0].name != "initial_schema" {
		t.Fatalf("embedded set does not start with the baseline: %+v", migs)
	}
}

// legacySchema is the schema every database had before numbered migrations,
// kept as the fixture for adopting an existing database. It must not change.
const legacySchema = `
CREATE TABLE IF NOT EXISTS users (
  id                   TEXT PRIMARY KEY,
  email                TEXT UNIQUE NOT NULL,
  username             TEXT UNIQUE NOT NULL,
  password_hash        TEXT NOT NULL,
  email_verified       BOOLEAN NOT NULL DEFAULT false,
  totp_enabled         BOOLEAN NOT NULL DEFAULT false,
  totp_secret          TEXT NOT NULL DEFAULT '',
  pending_totp_secret  TEXT NOT NULL DEFAULT '',
  created_at           TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS orgs (
  id           TEXT PRIMARY KEY,
  name         TEXT UNIQUE NOT NULL,
  display_name TEXT NOT NULL DEFAULT '',
  description  TEXT NOT NULL DEFAULT '',
  created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS org_members (
  org_id  TEXT NOT NULL REFERENCES orgs(id)  ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  role    TEXT NOT NULL CHECK (role IN ('owner','admin','member')),
  PRIMARY KEY (org_id, user_id)
);

CREATE TABLE IF NOT EXISTS packages (
  id          TEXT PRIMARY KEY,
  org_id      TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  visibility  TEXT NOT NULL DEFAULT 'public' CHECK (visibility IN ('public','private')),
  created_by  TEXT REFERENCES users(id),
  created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  UNIQUE (org_id, name)
);

CREATE TABLE IF NOT EXISTS package_versions (
  id           TEXT PRIMARY KEY,
  package_id   TEXT NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
  version      TEXT NOT NULL,
  tarball_key  TEXT NOT NULL,
  tarball_sha  TEXT NOT NULL,
  tarball_size BIGINT NOT NULL DEFAULT 0,
  manifest     TEXT NOT NULL DEFAULT '{}',
  deprecated   TEXT,
  published_by TEXT REFERENCES users(id),
  published_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  UNIQUE (package_id, version)
);

CREATE TABLE IF NOT EXISTS tokens (
  id          TEXT PRIMARY KEY,
  user_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  org_id      TEXT REFERENCES orgs(id) ON DELETE SET NULL,
  name        TEXT NOT NULL,
  token_hash  TEXT UNIQUE NOT NULL,
  scopes      TEXT NOT NULL DEFAULT '["read"]',
  expires_at  TIMESTAMPTZ,
  last_used   TIMESTAMPTZ,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_packages_org  ON packages(org_id);
CREATE INDEX IF NOT EXISTS idx_versions_pkg  ON package_versions(package_id);
CREATE INDEX IF NOT EXISTS idx_tokens_user   ON tokens(user_id);

CREATE TABLE IF NOT EXISTS email_verification_tokens (
  token      TEXT PRIMARY KEY,
  user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at TIMESTAMPTZ NOT NULL
);

-- Migrations for existing tables (safe to re-run)
ALTER TABLE users ADD COLUMN IF NOT EXISTS email_verified      BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE users ADD COLUMN IF NOT EXISTS totp_enabled        BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE users ADD COLUMN IF NOT EXISTS totp_secret         TEXT NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN IF NOT EXISTS pending_totp_secret TEXT NOT NULL DEFAULT '';
ALTER TABLE tokens ADD COLUMN IF NOT EXISTS parent_token_id TEXT REFERENCES tokens(id) ON DELETE CASCADE;
CREATE INDEX IF NOT EXISTS tokens_parent_token_id ON tokens(parent_token_id);
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ;

-- Emails and usernames are unique regardless of case. The indexes are only
-- created when existing data has no case-duplicates, so an older database
-- with such accounts still starts (those accounts keep working).
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM users GROUP BY lower(email) HAVING count(*) > 1) THEN
    CREATE UNIQUE INDEX IF NOT EXISTS users_email_lower ON users (lower(email));
  END IF;
  IF NOT EXISTS (SELECT 1 FROM users GROUP BY lower(username) HAVING count(*) > 1) THEN
    CREATE UNIQUE INDEX IF NOT EXISTS users_username_lower ON users (lower(username));
  END IF;
END $$;
`

// embeddedLedger is the ledger a database holds once every embedded
// migration has run, in order.
func embeddedLedger(t *testing.T) []ledgerRow {
	t.Helper()
	migs, err := loadMigrations(migrationFiles, "migrations")
	if err != nil {
		t.Fatal(err)
	}
	rows := make([]ledgerRow, 0, len(migs))
	for _, m := range migs {
		rows = append(rows, ledgerRow{m.version, m.name})
	}
	return rows
}

func TestOpenExistingRefusesAPendingMigration(t *testing.T) {
	dsn := migrateTestDSN(t)
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("migrate: %v", err)
	}
	_ = d.Close()
	c := inspectDB(t, dsn)
	if _, err := c.Exec(`DELETE FROM schema_migrations WHERE version = (SELECT max(version) FROM schema_migrations)`); err != nil {
		t.Fatalf("drop ledger row: %v", err)
	}
	if got, err := OpenExisting(dsn); err == nil {
		_ = got.Close()
		t.Fatal("OpenExisting accepted a database missing a migration")
	}
}

func TestOpenExistingAcceptsAMigratedDatabase(t *testing.T) {
	dsn := migrateTestDSN(t)
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("migrate: %v", err)
	}
	_ = d.Close()
	got, err := OpenExisting(dsn)
	if err != nil {
		t.Fatalf("OpenExisting on a migrated database: %v", err)
	}
	_ = got.Close()
}

// OpenExisting is for read-only operator tools: every connection it opens
// refuses writes, whatever the role could do, in both DSN forms.
func TestOpenExistingRefusesWrites(t *testing.T) {
	dsn := migrateTestDSN(t)
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("migrate: %v", err)
	}
	_ = d.Close()
	u, err := url.Parse(dsn)
	if err != nil {
		t.Fatal(err)
	}
	pw, _ := u.User.Password()
	keyword := fmt.Sprintf("host=%s port=%s user=%s password=%s dbname=%s sslmode=disable",
		u.Hostname(), u.Port(), u.User.Username(), pw, strings.TrimPrefix(u.Path, "/"))
	for name, form := range map[string]string{"url": dsn, "keyword": keyword} {
		t.Run(name, func(t *testing.T) {
			ro, err := OpenExisting(form)
			if err != nil {
				t.Fatalf("OpenExisting: %v", err)
			}
			defer ro.Close()
			if _, err := ro.conn.Exec(`CREATE TABLE should_not_exist (id int)`); err == nil {
				t.Fatal("OpenExisting allowed a CREATE TABLE")
			}
			if _, err := ro.conn.Exec(`DELETE FROM schema_migrations`); err == nil {
				t.Fatal("OpenExisting allowed a DELETE")
			}
			// Reads still work on every pooled connection.
			var n int
			if err := ro.conn.QueryRow(`SELECT count(*) FROM schema_migrations`).Scan(&n); err != nil || n == 0 {
				t.Fatalf("read failed: %d, %v", n, err)
			}
		})
	}
}
