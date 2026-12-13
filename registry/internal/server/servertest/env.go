// Package servertest runs the registry server in-process against PostgreSQL,
// with a fresh database for every test. Tests that use it skip unless
// VELD_TEST_DSN names a PostgreSQL server, for example
//
//	VELD_TEST_DSN=postgres://veld:veld@127.0.0.1:5432/veld?sslmode=disable
//
// The DSN is used only to create and drop the per-test databases, which are
// named VELD_TEST_DB_PREFIX (default "veld_test_") followed by random hex.
package servertest

import (
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"fmt"
	"net/http/httptest"
	"net/url"
	"os"
	"regexp"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	_ "github.com/lib/pq" // the "postgres" driver used by the server and the helpers
)

const (
	dsnEnv        = "VELD_TEST_DSN"
	prefixEnv     = "VELD_TEST_DB_PREFIX"
	defaultPrefix = "veld_test_"
	// JWTSecret is the session signing key of every test server.
	JWTSecret = "servertest-secret-0123456789"
)

var prefixRe = regexp.MustCompile(`^[a-z][a-z0-9_]{0,30}$`)

// Env is one registry server, its httptest listener and its own database.
type Env struct {
	t        *testing.T
	URL      string // base URL of the server, no trailing slash
	DBName   string
	admin    *sql.DB // a connection to the test database, for direct inspection
	srv      *server.Server
	ts       *httptest.Server
	testDSN  string // connection string of the test database
	adminDSN string // the DSN that can create and drop databases
}

// New creates an empty database, starts the registry server on it and
// registers the cleanup that stops the server and drops the database. It
// skips the test when VELD_TEST_DSN is unset.
func New(t *testing.T) *Env {
	t.Helper()
	dsn := os.Getenv(dsnEnv)
	if dsn == "" {
		t.Skipf("%s is not set: skipping the PostgreSQL test", dsnEnv)
	}
	testDSN, name, err := testDatabaseDSN(dsn)
	if err != nil {
		t.Fatal(err)
	}
	if err := createDatabase(dsn, name); err != nil {
		t.Fatalf("create test database: %v", err)
	}
	e := &Env{t: t, DBName: name, testDSN: testDSN, adminDSN: dsn}
	t.Cleanup(func() { e.dropDatabase() })

	srv, err := server.New(server.Config{
		DSN:         testDSN,
		StoragePath: t.TempDir(),
		JWTSecret:   JWTSecret,
		BaseURL:     "http://registry.test",
	})
	if err != nil {
		t.Fatalf("start registry: %v", err)
	}
	e.srv = srv
	e.ts = httptest.NewServer(srv.Handler())
	e.URL = e.ts.URL
	t.Cleanup(func() {
		e.ts.Close()
		srv.Close()
		if e.admin != nil {
			_ = e.admin.Close()
		}
	})
	if e.admin, err = sql.Open("postgres", testDSN); err != nil {
		t.Fatal(err)
	}
	return e
}

// DB returns a connection to the test's database, for checks the HTTP API
// does not offer (row counts, forced visibility, legacy data).
func (e *Env) DB() *sql.DB { return e.admin }

// DSN returns the connection string of the test's database.
func (e *Env) DSN() string { return e.testDSN }

func (e *Env) dropDatabase() {
	if err := dropDatabase(e.adminDSN, e.DBName); err != nil {
		e.t.Errorf("drop test database %s: %v", e.DBName, err)
	}
}

// testDatabaseDSN returns the DSN of a new database name built from the
// admin DSN, with the prefix from the environment.
func testDatabaseDSN(adminDSN string) (string, string, error) {
	prefix := defaultPrefix
	if p := os.Getenv(prefixEnv); p != "" {
		prefix = p
	}
	if !prefixRe.MatchString(prefix) {
		return "", "", fmt.Errorf("%s must be lowercase letters, digits and '_', starting with a letter", prefixEnv)
	}
	var b [6]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", "", err
	}
	name := prefix + hex.EncodeToString(b[:])
	u, err := url.Parse(adminDSN)
	if err != nil || (u.Scheme != "postgres" && u.Scheme != "postgresql") {
		return "", "", fmt.Errorf("%s must be a postgres:// URL", dsnEnv)
	}
	u.Path = "/" + name
	return u.String(), name, nil
}

func createDatabase(adminDSN, name string) error {
	db, err := sql.Open("postgres", adminDSN)
	if err != nil {
		return err
	}
	defer db.Close()
	_, err = db.Exec(`CREATE DATABASE "` + name + `"`)
	return err
}

func dropDatabase(adminDSN, name string) error {
	db, err := sql.Open("postgres", adminDSN)
	if err != nil {
		return err
	}
	defer db.Close()
	_, err = db.Exec(`DROP DATABASE IF EXISTS "` + name + `" WITH (FORCE)`)
	return err
}
