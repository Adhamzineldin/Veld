package main

import (
	"bytes"
	"database/sql"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// Without the confirming flag nothing is loaded and nothing is even opened.
func TestSeedDemoRefusesWithoutTheFlag(t *testing.T) {
	noConfigFile(t)
	var out, errOut bytes.Buffer
	err := run([]string{"admin", "seed-demo", "--dsn", "postgres://nobody@127.0.0.1:1/none"}, nil, &out, &errOut)
	if err == nil || !strings.Contains(err.Error(), "--yes-load-demo-data") {
		t.Fatalf("err = %v, want a refusal that names the flag", err)
	}
	if out.Len() != 0 {
		t.Fatalf("output %q: nothing may run without the flag", out.String())
	}
}

func demoCount(t *testing.T, db *sql.DB, query string) int {
	t.Helper()
	var n int
	if err := db.QueryRow(query).Scan(&n); err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	return n
}

// The seed builds the demo story, and running it again changes nothing.
func TestSeedDemoLoadsTheStoryAndIsRerunnable(t *testing.T) {
	e := servertest.Database(t)
	args := []string{"admin", "seed-demo", "--yes-load-demo-data", "--dsn", e.DSN(), "--storage", t.TempDir()}
	run1 := func() string {
		var out, errOut bytes.Buffer
		if err := run(args, nil, &out, &errOut); err != nil {
			t.Fatalf("seed-demo: %v\n%s", err, out.String())
		}
		return out.String()
	}
	first := run1()
	if !strings.Contains(first, "demo data loaded") {
		t.Fatalf("no summary printed: %q", first)
	}
	checks := map[string]int{
		`SELECT count(*) FROM orgs WHERE name LIKE 'demo-%'`:                                      2,
		`SELECT count(*) FROM users WHERE username LIKE 'demo-%'`:                                 3,
		`SELECT count(*) FROM package_versions WHERE deleted_at IS NULL`:                          8,
		`SELECT count(*) FROM package_versions WHERE deprecated IS NOT NULL AND deprecated <> ''`: 2,
		`SELECT count(*) FROM package_versions WHERE yanked_at IS NOT NULL`:                       1,
		`SELECT count(*) FROM package_versions WHERE kind = 'service'`:                            5,
		`SELECT count(*) FROM package_dependencies`:                                               5,
	}
	for q, want := range checks {
		if got := demoCount(t, e.DB(), q); got != want {
			t.Errorf("%s = %d, want %d", q, got, want)
		}
	}
	if got := demoCount(t, e.DB(), `SELECT count(*) FROM deployments`); got != 5 {
		t.Errorf("deployments = %d, want 5", got)
	}

	second := run1()
	if !strings.Contains(second, "already there") {
		t.Errorf("the second run did not report what already existed: %q", second)
	}
	for q, want := range checks {
		if got := demoCount(t, e.DB(), q); got != want {
			t.Errorf("after a second run: %s = %d, want %d", q, got, want)
		}
	}
}
