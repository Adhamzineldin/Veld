package main

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// admin orphan-blobs lists by default, deletes only with --delete, and leaves
// a published tarball and a young file alone.
func TestAdminOrphanBlobsListsThenDeletes(t *testing.T) {
	noConfigFile(t)
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")

	orphan := filepath.Join(e.StorageDir(), "blobs", "sha256", "ab", "ab"+strings.Repeat("0", 62)+".tar.gz")
	young := filepath.Join(e.StorageDir(), "blobs", "sha256", "cd", "cd"+strings.Repeat("0", 62)+".tar.gz")
	for _, p := range []string{orphan, young} {
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte("stray"), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	old := time.Now().Add(-3 * time.Hour)
	if err := os.Chtimes(orphan, old, old); err != nil {
		t.Fatal(err)
	}
	args := []string{"admin", "orphan-blobs", "--dsn", e.DSN(), "--storage", e.StorageDir()}

	var out, errOut bytes.Buffer
	if err := run(args, nil, &out, &errOut); err != nil {
		t.Fatalf("list: %v", err)
	}
	if !strings.Contains(out.String(), "orphan blobs/sha256/ab/ab") || !strings.Contains(out.String(), "1 orphaned file(s), 5 bytes; nothing deleted") {
		t.Fatalf("list output: %s", out.String())
	}
	if _, err := os.Stat(orphan); err != nil {
		t.Fatal("a listing deleted the orphan")
	}

	out.Reset()
	if err := run(append(args, "--delete"), nil, &out, &errOut); err != nil {
		t.Fatalf("delete: %v", err)
	}
	if !strings.Contains(out.String(), "deleted 1 of 1 orphaned file(s)") {
		t.Fatalf("delete output: %s", out.String())
	}
	if _, err := os.Stat(orphan); err == nil {
		t.Fatal("--delete left the orphan")
	}
	if _, err := os.Stat(young); err != nil {
		t.Fatal("--delete removed a file younger than --min-age")
	}

	// Shorter --min-age includes the young file; the published tarball is never listed.
	out.Reset()
	if err := run(append(args, "--min-age", "0s"), nil, &out, &errOut); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(out.String(), "1 orphaned file(s)") || strings.Contains(out.String(), "lib") {
		t.Fatalf("min-age 0 output: %s", out.String())
	}
}
