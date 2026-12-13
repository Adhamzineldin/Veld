package blobs

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

func digestOf(b []byte) string {
	sum := sha256.Sum256(b)
	return hex.EncodeToString(sum[:])
}

func TestKeyIsContentAddressed(t *testing.T) {
	sha := digestOf([]byte("tarball"))
	key, err := Key(sha)
	if err != nil {
		t.Fatal(err)
	}
	want := "blobs/sha256/" + sha[:2] + "/" + sha + ".tar.gz"
	if key != want {
		t.Fatalf("Key = %q, want %q", key, want)
	}
}

func TestKeyRejectsAnythingButADigest(t *testing.T) {
	good := digestOf([]byte("x"))
	for _, sha := range []string{
		"",
		good[:63],
		good + "0",
		strings.ToUpper(good),
		"../" + good[3:],
		strings.Repeat("g", 64),
	} {
		if key, err := Key(sha); err == nil {
			t.Errorf("Key(%q) = %q, want an error", sha, key)
		}
	}
}

// newStore builds a Store over a temporary directory. Read does not touch the
// database, so the Store has no DB.
func newStore(t *testing.T) (*Store, string) {
	t.Helper()
	dir := t.TempDir()
	backend, err := storage.NewLocal(dir)
	if err != nil {
		t.Fatal(err)
	}
	return &Store{backend: backend}, dir
}

func writeBlob(t *testing.T, s *Store, key string, data []byte) {
	t.Helper()
	if _, err := s.backend.Put(key, strings.NewReader(string(data))); err != nil {
		t.Fatal(err)
	}
}

func TestReadReturnsVerifiedBytes(t *testing.T) {
	s, _ := newStore(t)
	data := []byte("verified tarball bytes")
	sha := digestOf(data)
	key, _ := Key(sha)
	writeBlob(t, s, key, data)

	got, err := s.Read(key, sha, int64(len(data)))
	if err != nil {
		t.Fatalf("Read: %v", err)
	}
	if string(got) != string(data) {
		t.Fatalf("Read returned %q, want %q", got, data)
	}
}

func TestReadRefusesCorruptOrWrongSizedBlobs(t *testing.T) {
	s, _ := newStore(t)
	data := []byte("the bytes the database recorded")
	sha := digestOf(data)
	key, _ := Key(sha)

	writeBlob(t, s, key, []byte("the bytes a disk error left behind"))
	if _, err := s.Read(key, sha, int64(len(data))); !errors.Is(err, ErrCorrupt) {
		t.Fatalf("corrupt blob: err %v, want ErrCorrupt", err)
	}

	writeBlob(t, s, key, append(data, '!'))
	if _, err := s.Read(key, sha, int64(len(data))); !errors.Is(err, ErrCorrupt) {
		t.Fatalf("longer blob: err %v, want ErrCorrupt", err)
	}
}

func TestReadReportsAMissingBlob(t *testing.T) {
	s, _ := newStore(t)
	sha := digestOf([]byte("never written"))
	key, _ := Key(sha)
	if _, err := s.Read(key, sha, 13); !errors.Is(err, ErrNotFound) {
		t.Fatalf("missing blob: err %v, want ErrNotFound", err)
	}
}

func TestReadWorksOnALegacyKey(t *testing.T) {
	s, dir := newStore(t)
	data := []byte("legacy tarball")
	legacy := "acme/lib/1.0.0-0123.tar.gz"
	writeBlob(t, s, legacy, data)
	if _, err := os.Stat(filepath.Join(dir, "acme")); err != nil {
		t.Fatal(err)
	}
	got, err := s.Read(legacy, digestOf(data), int64(len(data)))
	if err != nil || string(got) != string(data) {
		t.Fatalf("legacy Read: %q, %v", got, err)
	}
}

// A source that does not hash to the recorded digest must never reach the
// blob key, not even briefly: the check runs before the write.
func TestEnsureRefusesASourceBeforeWritingIt(t *testing.T) {
	s, _ := newStore(t)
	recorded := digestOf([]byte("the bytes the database recorded"))
	key, _ := Key(recorded)
	open := func() (io.ReadCloser, error) {
		return io.NopCloser(strings.NewReader("bytes that do not match")), nil
	}

	if err := s.ensure(key, recorded, open); !errors.Is(err, ErrCorrupt) {
		t.Fatalf("ensure with a mismatched source: err %v, want ErrCorrupt", err)
	}
	if rc, err := s.backend.Get(key); err == nil {
		rc.Close()
		t.Fatalf("a mismatched source left a file at %s", key)
	}
}
