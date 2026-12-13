package main

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// legacyize moves the stored file of a version to an old path key and points
// the row at it, the state of a registry from before content-addressed keys.
func legacyize(t *testing.T, e *servertest.Env, version string) (legacy, blob string) {
	t.Helper()
	if err := e.DB().QueryRow(`SELECT tarball_key FROM package_versions WHERE version=$1`, version).Scan(&blob); err != nil {
		t.Fatal(err)
	}
	legacy = "acme/demo/" + version + "-legacy.tar.gz"
	dst := filepath.Join(e.StorageDir(), filepath.FromSlash(legacy))
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(filepath.Join(e.StorageDir(), filepath.FromSlash(blob)), dst); err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE package_versions SET tarball_key=$1 WHERE version=$2`, legacy, version); err != nil {
		t.Fatal(err)
	}
	return legacy, blob
}

func exists(dir, key string) bool {
	_, err := os.Stat(filepath.Join(dir, filepath.FromSlash(key)))
	return err == nil
}

func keyOf(t *testing.T, e *servertest.Env, version string) string {
	t.Helper()
	var key string
	if err := e.DB().QueryRow(`SELECT tarball_key FROM package_versions WHERE version=$1`, version).Scan(&key); err != nil {
		t.Fatal(err)
	}
	return key
}

// migrate-storage: the dry run changes nothing, a real run moves the files, a
// second run has nothing left, and a file that does not match its sha256 is
// reported, left alone and makes the command fail.
func TestMigrateStorageCommand(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(s, "acme")
	e.PublishOK(s, "acme", "demo", "1.0.0")
	e.PublishOK(s, "acme", "demo", "1.0.1")
	legacy1, blob1 := legacyize(t, e, "1.0.0")
	legacy2, _ := legacyize(t, e, "1.0.1")
	if err := os.WriteFile(filepath.Join(e.StorageDir(), filepath.FromSlash(legacy2)), []byte("junk"), 0o644); err != nil {
		t.Fatal(err)
	}
	args := func(extra ...string) []string {
		return append([]string{"migrate-storage", "--dsn", e.DSN(), "--storage", e.StorageDir()}, extra...)
	}
	runIt := func(extra ...string) (string, error) {
		var out, errOut bytes.Buffer
		err := run(args(extra...), nil, &out, &errOut)
		return out.String(), err
	}

	out, err := runIt("--dry-run")
	if err == nil || !strings.Contains(out, "1 tarball(s) would move, 1 would stay") {
		t.Fatalf("dry run: out %q, err %v; want 1 would move, 1 would stay, and a failure", out, err)
	}
	if keyOf(t, e, "1.0.0") != legacy1 || !exists(e.StorageDir(), legacy1) || exists(e.StorageDir(), blob1) {
		t.Fatal("the dry run changed the row or the files")
	}

	out, err = runIt()
	if err == nil || !strings.Contains(out, "migrated 1 tarball(s), 1 left") {
		t.Fatalf("run: out %q, err %v; want 1 migrated, 1 left, and a failure", out, err)
	}
	if keyOf(t, e, "1.0.0") != blob1 || !exists(e.StorageDir(), blob1) || exists(e.StorageDir(), legacy1) {
		t.Fatal("the migrated version is not on its blob key")
	}
	if keyOf(t, e, "1.0.1") != legacy2 || !exists(e.StorageDir(), legacy2) {
		t.Fatal("the mismatched version was touched")
	}

	out, err = runIt()
	if err == nil || !strings.Contains(out, "migrated 0 tarball(s), 1 left") {
		t.Fatalf("second run: out %q, err %v; want nothing new migrated", out, err)
	}
	if err := os.Remove(filepath.Join(e.StorageDir(), filepath.FromSlash(legacy2))); err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE package_versions SET deleted_at=NOW() WHERE version='1.0.1'`); err != nil {
		t.Fatal(err)
	}
	if out, err = runIt(); err != nil || !strings.Contains(out, "migrated 0 tarball(s), 0 left") {
		t.Fatalf("clean run: out %q, err %v; want success with nothing to do", out, err)
	}
}

func TestMigrateStorageNeedsADatabase(t *testing.T) {
	noConfigFile(t)
	var out, errOut bytes.Buffer
	err := run([]string{"migrate-storage"}, nil, &out, &errOut)
	if err == nil || !strings.Contains(err.Error(), "database DSN is required") {
		t.Fatalf("got %v, want the DSN check", err)
	}
}
