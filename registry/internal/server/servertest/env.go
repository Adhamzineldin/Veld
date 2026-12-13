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
	"sync"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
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

// Env is one test database. Start runs a registry server on it.
type Env struct {
	t        *testing.T
	URL      string // base URL of the running server, no trailing slash
	DBName   string
	admin    *sql.DB // a connection to the test database, for direct inspection
	ts       *httptest.Server
	storage  string           // the tarball directory of the running server
	testDSN  string           // connection string of the test database
	adminDSN string           // the DSN that can create and drop databases
	limits   ratelimit.Limits // the rate limits of the running server
	mu       sync.Mutex
	sessions map[string]Session // last session per lower-case username, for AddMember
}

// generous is the rate limit of servers from New: high enough that the API
// tests, which make many requests from one address, never hit it. Tests of
// the limits themselves use NewWithLimits.
var generous = ratelimit.Limits{
	LoginPerIP:         1 << 20,
	LoginFailures:      1 << 20,
	RegisterPerIP:      1 << 20,
	TwoFactorFailures:  1 << 20,
	TokensPerAccount:   1 << 20,
	PublishPerToken:    1 << 20,
	ResendVerification: 1 << 20,
	Invitations:        1 << 20,
}

// New creates an empty database and starts the registry server on it.
func New(t *testing.T) *Env {
	t.Helper()
	e := Database(t)
	e.Start()
	return e
}

// Database creates an empty database for the test and registers the cleanup
// that drops it. It skips the test when VELD_TEST_DSN is unset. No server
// runs yet: call Start after any setup that must come before the server
// migrates the schema.
func Database(t *testing.T) *Env {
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
	e := &Env{t: t, DBName: name, testDSN: testDSN, adminDSN: dsn, limits: generous}
	t.Cleanup(func() {
		if err := dropDatabase(dsn, name); err != nil {
			t.Errorf("drop test database %s: %v", name, err)
		}
	})
	if e.admin, err = sql.Open("postgres", testDSN); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = e.admin.Close() })
	return e
}

// Start runs the registry server on the test database and serves it over
// HTTP until the test ends.
func (e *Env) Start() { e.StartWith(nil) }

// StartWith is Start with a chance to change the server configuration first,
// for tests of a setting (a limit, the registration mode, SMTP). The
// defaults are the test defaults: registration open, no SMTP.
func (e *Env) StartWith(configure func(*server.Config)) {
	e.t.Helper()
	dir, err := os.MkdirTemp("", "veld-storage-")
	if err != nil {
		e.t.Fatal(err)
	}
	e.storage = dir
	e.t.Cleanup(func() { removeEventually(e.t, dir) })
	cfg := server.Config{
		DSN:          e.testDSN,
		StoragePath:  e.storage,
		JWTSecret:    JWTSecret,
		BaseURL:      "http://registry.test",
		Registration: handlers.Registration{Mode: handlers.RegistrationOpen},
		RateLimits:   e.limits,
	}
	if configure != nil {
		configure(&cfg)
	}
	srv, err := server.New(cfg)
	if err != nil {
		e.t.Fatalf("start registry: %v", err)
	}
	e.ts = httptest.NewServer(srv.Handler())
	e.URL = e.ts.URL
	e.t.Cleanup(func() {
		e.ts.Close()
		srv.Close()
	})
}

// DB returns a connection to the test's database, for checks the HTTP API
// does not offer (row counts, forced visibility, legacy data).
func (e *Env) DB() *sql.DB { return e.admin }

// StorageDir returns the directory where the running server keeps tarballs.
func (e *Env) StorageDir() string { return e.storage }

// DSN returns the connection string of the test's database.
func (e *Env) DSN() string { return e.testDSN }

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
	return adminExec(adminDSN, `CREATE DATABASE "`+name+`"`)
}

func dropDatabase(adminDSN, name string) error {
	return adminExec(adminDSN, `DROP DATABASE IF EXISTS "`+name+`" WITH (FORCE)`)
}

func adminExec(adminDSN, stmt string) error {
	db, err := sql.Open("postgres", adminDSN)
	if err != nil {
		return err
	}
	defer db.Close()
	_, err = db.Exec(stmt)
	return err
}

// removeEventually deletes dir, retrying for a few seconds: on Windows a file
// that was just written can keep its directory busy for a moment.
func removeEventually(t *testing.T, dir string) {
	t.Helper()
	var err error
	for i := 0; i < 25; i++ {
		if err = os.RemoveAll(dir); err == nil {
			return
		}
		time.Sleep(200 * time.Millisecond)
	}
	t.Errorf("remove storage directory %s: %v", dir, err)
}

// NewWithLimits is New with the given rate limits. A zero count takes its
// default, so ratelimit.Limits{} runs the server with the production limits.
func NewWithLimits(t *testing.T, l ratelimit.Limits) *Env {
	t.Helper()
	e := Database(t)
	e.limits = l
	e.Start()
	return e
}
