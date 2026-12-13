package db

import (
	"database/sql"
	"fmt"
	"strings"
	"testing"
)

// schemaShape lists every column and index of the public schema, so a fresh
// database and an adopted one can be compared.
func schemaShape(t *testing.T, c *sql.DB) []string {
	t.Helper()
	var out []string
	cols, err := c.Query(`SELECT 'col ' || table_name || '.' || column_name || ' ' || data_type || ' ' || is_nullable
		FROM information_schema.columns WHERE table_schema = 'public' ORDER BY 1`)
	if err != nil {
		t.Fatal(err)
	}
	defer cols.Close()
	for cols.Next() {
		var s string
		if err := cols.Scan(&s); err != nil {
			t.Fatal(err)
		}
		out = append(out, s)
	}
	idx, err := c.Query(`SELECT 'idx ' || tablename || ' ' || indexdef FROM pg_indexes WHERE schemaname = 'public' ORDER BY 1`)
	if err != nil {
		t.Fatal(err)
	}
	defer idx.Close()
	for idx.Next() {
		var s string
		if err := idx.Scan(&s); err != nil {
			t.Fatal(err)
		}
		out = append(out, s)
	}
	return out
}

// An adopted database must end with exactly the schema a fresh one has.
func TestMigrateAdoptedSchemaMatchesFreshSchema(t *testing.T) {
	freshDSN := migrateTestDSN(t)
	fresh, err := openEmbedded(freshDSN)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = fresh.Close() })

	oldDSN := migrateTestDSN(t)
	oc := inspectDB(t, oldDSN)
	if _, err := oc.Exec(legacySchema); err != nil {
		t.Fatalf("create pre-migration schema: %v", err)
	}
	adopted, err := openEmbedded(oldDSN)
	if err != nil {
		t.Fatalf("adopt: %v", err)
	}
	t.Cleanup(func() { _ = adopted.Close() })

	want := schemaShape(t, inspectDB(t, freshDSN))
	got := schemaShape(t, oc)
	if fmt.Sprint(got) != fmt.Sprint(want) {
		t.Fatalf("adopted schema differs from a fresh one.\nmissing: %v\nextra: %v",
			diffLines(want, got), diffLines(got, want))
	}
}

// The columns and indexes the code depends on exist after adoption.
func TestMigrateAdoptionAddsLateColumnsAndIndexes(t *testing.T) {
	dsn := migrateTestDSN(t)
	c := inspectDB(t, dsn)
	if _, err := c.Exec(legacySchema); err != nil {
		t.Fatal(err)
	}
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("adopt: %v", err)
	}
	t.Cleanup(func() { _ = d.Close() })
	for _, col := range [][2]string{{"tokens", "parent_token_id"}, {"package_versions", "deleted_at"}} {
		var n int
		if err := c.QueryRow(`SELECT count(*) FROM information_schema.columns
			WHERE table_name = $1 AND column_name = $2`, col[0], col[1]).Scan(&n); err != nil || n != 1 {
			t.Errorf("column %s.%s missing after adoption (n=%d err=%v)", col[0], col[1], n, err)
		}
	}
	for _, idx := range []string{"users_email_lower", "users_username_lower", "tokens_parent_token_id"} {
		var n int
		if err := c.QueryRow(`SELECT count(*) FROM pg_indexes WHERE indexname = $1`, idx).Scan(&n); err != nil || n != 1 {
			t.Errorf("index %s missing after adoption (n=%d err=%v)", idx, n, err)
		}
	}
}

// Case-duplicate accounts stop the upgrade with a message, and leave no
// half-applied migration behind.
func TestMigrateAdoptionRefusesCaseDuplicateAccounts(t *testing.T) {
	dsn := migrateTestDSN(t)
	c := inspectDB(t, dsn)
	if _, err := c.Exec(legacySchema); err != nil {
		t.Fatal(err)
	}
	if _, err := c.Exec(`INSERT INTO users(id, email, username, password_hash) VALUES
		('u1', 'Bob@example.test', 'bob', 'h'), ('u2', 'bob@example.test', 'bob2', 'h')`); err != nil {
		t.Fatal(err)
	}
	_, err := openEmbedded(dsn)
	if err == nil {
		t.Fatal("start-up succeeded with accounts that differ only by case")
	}
	for _, want := range []string{"0002", "email", "case"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("error %q does not mention %q", err, want)
		}
	}
	var n int
	if err := c.QueryRow(`SELECT count(*) FROM schema_migrations WHERE version = 2`).Scan(&n); err != nil || n != 0 {
		t.Fatalf("migration 2 recorded despite the failure (n=%d err=%v)", n, err)
	}
	if _, err := c.Exec(`DELETE FROM users WHERE id = 'u2'`); err != nil {
		t.Fatal(err)
	}
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("start after the operator removed the duplicate: %v", err)
	}
	_ = d.Close()
}

func diffLines(a, b []string) []string {
	in := map[string]bool{}
	for _, s := range b {
		in[s] = true
	}
	var out []string
	for _, s := range a {
		if !in[s] {
			out = append(out, s)
		}
	}
	return out
}
