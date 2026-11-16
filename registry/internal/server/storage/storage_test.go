package storage

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// TestLocalRejectsKeysOutsideRoot reproduces F-REG-02: publish built keys
// from unvalidated org, name and version, and Put/Get/Delete followed them
// outside the storage root.
func TestLocalRejectsKeysOutsideRoot(t *testing.T) {
	parent := t.TempDir()
	store, err := NewLocal(filepath.Join(parent, "store"))
	if err != nil {
		t.Fatal(err)
	}
	victim := filepath.Join(parent, "victim.tar.gz")
	if err := os.WriteFile(victim, []byte("other tenant"), 0o644); err != nil {
		t.Fatal(err)
	}
	keys := []string{
		"../victim.tar.gz",
		"acme/../../victim.tar.gz",
		"acme/auth/../../../victim.tar.gz",
		"/etc/passwd",
		`acme\..\..\victim.tar.gz`,
		"C:/windows/x.tar.gz",
		"acme//auth.tar.gz",
		"acme/./auth.tar.gz",
		"",
	}
	for _, key := range keys {
		t.Run(key, func(t *testing.T) {
			if _, err := store.Put(key, strings.NewReader("evil")); !errors.Is(err, ErrUnsafeKey) {
				t.Fatalf("Put(%q) = %v, want %v", key, err, ErrUnsafeKey)
			}
			if _, err := store.Get(key); !errors.Is(err, ErrUnsafeKey) {
				t.Fatalf("Get(%q) = %v, want %v", key, err, ErrUnsafeKey)
			}
			if err := store.Delete(key); !errors.Is(err, ErrUnsafeKey) {
				t.Fatalf("Delete(%q) = %v, want %v", key, err, ErrUnsafeKey)
			}
		})
	}
	if got, err := os.ReadFile(victim); err != nil || string(got) != "other tenant" {
		t.Fatalf("file outside the store changed: %q, %v", got, err)
	}
}

func TestLocalRoundTrip(t *testing.T) {
	store, err := NewLocal(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if _, err := store.Put("acme/auth/1.0.0.tar.gz", strings.NewReader("pkg")); err != nil {
		t.Fatalf("Put: %v", err)
	}
	if n, err := store.Size("acme/auth/1.0.0.tar.gz"); err != nil || n != 3 {
		t.Fatalf("Size = %d, %v", n, err)
	}
	if err := store.Delete("acme/auth/1.0.0.tar.gz"); err != nil {
		t.Fatalf("Delete: %v", err)
	}
}
