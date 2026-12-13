package server_test

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// publishOne publishes acme/demo@1.0.0 and returns the file's path on disk.
func publishOne(t *testing.T) (*servertest.Env, string) {
	t.Helper()
	e := servertest.New(t)
	e.Start()
	s := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(s, "acme")
	e.PublishOK(s, "acme", "demo", "1.0.0")
	var key string
	if err := e.DB().QueryRow(`SELECT tarball_key FROM package_versions LIMIT 1`).Scan(&key); err != nil {
		t.Fatalf("read tarball key: %v", err)
	}
	return e, filepath.Join(e.StorageDir(), filepath.FromSlash(key))
}

func verify(t *testing.T, e *servertest.Env) server.VerifyReport {
	t.Helper()
	rep, err := server.VerifyStorage(e.DSN(), e.StorageDir())
	if err != nil {
		t.Fatalf("VerifyStorage: %v", err)
	}
	return rep
}

func TestVerifyPassesOnAHealthyStore(t *testing.T) {
	e, _ := publishOne(t)
	rep := verify(t, e)
	if rep.Checked != 1 || len(rep.Problems) != 0 {
		t.Fatalf("healthy store: checked %d, problems %v", rep.Checked, rep.Problems)
	}
}

func TestVerifyReportsMissingAndCorruptFiles(t *testing.T) {
	e, file := publishOne(t)
	if err := os.WriteFile(file, []byte("tampered with, same name"), 0o644); err != nil {
		t.Fatal(err)
	}
	if rep := verify(t, e); len(rep.Problems) != 1 || !strings.HasPrefix(rep.Problems[0], "corrupt:") {
		t.Fatalf("changed file: problems %v, want one corrupt entry", rep.Problems)
	}
	if err := os.Remove(file); err != nil {
		t.Fatal(err)
	}
	if rep := verify(t, e); len(rep.Problems) != 1 || !strings.HasPrefix(rep.Problems[0], "missing:") {
		t.Fatalf("removed file: problems %v, want one missing entry", rep.Problems)
	}
}

func TestVerifyIgnoresDeletedVersions(t *testing.T) {
	e, file := publishOne(t)
	if _, err := e.DB().Exec(`UPDATE package_versions SET deleted_at = NOW()`); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(file); err != nil {
		t.Fatal(err)
	}
	rep := verify(t, e)
	if rep.Checked != 0 || len(rep.Problems) != 0 {
		t.Fatalf("deleted version: checked %d, problems %v; a tombstone has no file to check", rep.Checked, rep.Problems)
	}
}

func TestVerifyRefusesAMissingStorageDirectory(t *testing.T) {
	e := servertest.Database(t)
	srv, err := server.New(server.Config{DSN: e.DSN(), StoragePath: t.TempDir(), JWTSecret: servertest.JWTSecret})
	if err != nil {
		t.Fatalf("start registry: %v", err)
	}
	srv.Close()
	if _, err := server.VerifyStorage(e.DSN(), filepath.Join(t.TempDir(), "absent")); err == nil {
		t.Fatal("verify created or accepted a storage directory that does not exist")
	}
}

func TestVerifyNeverCreatesOrMigratesTheSchema(t *testing.T) {
	e := servertest.Database(t) // an empty database; no server has migrated it
	dir := t.TempDir()
	if _, err := server.VerifyStorage(e.DSN(), dir); err == nil {
		t.Fatal("verify on an empty database returned no error")
	}
	var tables string
	if err := e.DB().QueryRow(`SELECT coalesce(to_regclass('schema_migrations')::text, '') || coalesce(to_regclass('users')::text, '')`).Scan(&tables); err != nil {
		t.Fatalf("inspect tables: %v", err)
	}
	if tables != "" {
		t.Fatalf("verify created schema objects: %q", tables)
	}
}
