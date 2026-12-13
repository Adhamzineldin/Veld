package handlers

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"io/fs"
	"sync"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/blobs"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// memBackend is an in-memory storage.Backend for handler-level tests.
type memBackend struct {
	mu    sync.Mutex
	files map[string][]byte
}

func (m *memBackend) Put(key string, r io.Reader) (int64, error) {
	data, err := io.ReadAll(r)
	if err != nil {
		return 0, err
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	m.files[key] = data
	return int64(len(data)), nil
}

func (m *memBackend) Get(key string) (io.ReadCloser, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	data, ok := m.files[key]
	if !ok {
		return nil, fs.ErrNotExist
	}
	return io.NopCloser(bytes.NewReader(data)), nil
}

func (m *memBackend) Delete(key string) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	delete(m.files, key)
	return nil
}

func (m *memBackend) Size(key string) (int64, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	data, ok := m.files[key]
	if !ok {
		return 0, fs.ErrNotExist
	}
	return int64(len(data)), nil
}

// versionFor builds a live row for data stored under key.
func versionFor(t *testing.T, key string, data []byte) *models.PackageVersion {
	t.Helper()
	sum := sha256.Sum256(data)
	return &models.PackageVersion{
		Version:     "1.0.0",
		TarballKey:  key,
		TarballSHA:  hex.EncodeToString(sum[:]),
		TarballSize: int64(len(data)),
	}
}

// A download that read the row before a migration moved the file must find
// the bytes under the key the row has now, not answer 404.
func TestReadTarballFollowsAMigratedFile(t *testing.T) {
	data := []byte("tarball bytes that a migration moved")
	legacy := "acme/lib/1.0.0.tar.gz"
	stale := versionFor(t, legacy, data)
	blobKey, err := blobs.Key(stale.TarballSHA)
	if err != nil {
		t.Fatal(err)
	}
	be := &memBackend{files: map[string][]byte{blobKey: data}}
	store := blobs.New(nil, be)

	fresh := *stale
	fresh.TarballKey = blobKey
	got, err := readTarball(stale, func() (*models.PackageVersion, error) { return &fresh, nil }, store)
	if err != nil || !bytes.Equal(got, data) {
		t.Fatalf("readTarball after a migration: err %v, bytes %q; want the migrated bytes", err, got)
	}
}

// A file missing under a key the row still has is a real 404, and so is a
// version deleted while the download was running.
func TestReadTarballStillReportsAMissingFile(t *testing.T) {
	data := []byte("bytes that are gone")
	stale := versionFor(t, "acme/lib/1.0.0.tar.gz", data)
	store := blobs.New(nil, &memBackend{files: map[string][]byte{}})

	same := *stale
	if _, err := readTarball(stale, func() (*models.PackageVersion, error) { return &same, nil }, store); !errors.Is(err, blobs.ErrNotFound) {
		t.Fatalf("missing file, row unchanged: err %v, want ErrNotFound", err)
	}

	deleted := *stale
	now := time.Now()
	deleted.DeletedAt = &now
	if _, err := readTarball(stale, func() (*models.PackageVersion, error) { return &deleted, nil }, store); !errors.Is(err, blobs.ErrNotFound) {
		t.Fatalf("missing file, version deleted: err %v, want ErrNotFound", err)
	}
}
