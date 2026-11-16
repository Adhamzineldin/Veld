// Package storage provides the object-storage backend for tarballs.
package storage

import (
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
)

// Backend is the interface for tarball storage.
type Backend interface {
	// Put stores data under key and returns the number of bytes written.
	Put(key string, r io.Reader) (int64, error)
	// Get opens a reader for key.
	Get(key string) (io.ReadCloser, error)
	// Delete removes key.
	Delete(key string) error
	// Size returns the byte size of key.
	Size(key string) (int64, error)
}

// ErrUnsafeKey means a storage key would resolve outside the storage root
// (F-REG-02: keys are still built from publish input until content-addressed
// keys replace them).
var ErrUnsafeKey = errors.New("storage key escapes the storage root")

// Local stores tarballs on the local filesystem.
type Local struct{ root string }

// NewLocal creates a Local backend rooted at dir.
func NewLocal(dir string) (*Local, error) {
	root, err := filepath.Abs(dir)
	if err != nil {
		return nil, fmt.Errorf("resolve storage root %s: %w", dir, err)
	}
	if err := os.MkdirAll(root, 0o755); err != nil {
		return nil, err
	}
	return &Local{root: root}, nil
}

// path maps key to a file inside the root, refusing anything that would
// leave it. Keys are slash-separated relative paths such as
// "acme/auth/1.2.0.tar.gz"; absolute paths, volume names, backslashes and
// ".." segments are rejected outright, and the cleaned result must still sit
// under the root with a separator-terminated prefix (AGENTS.md §6).
func (l *Local) path(key string) (string, error) {
	if key == "" || strings.ContainsAny(key, `\:`) || strings.HasPrefix(key, "/") {
		return "", fmt.Errorf("%w: %q", ErrUnsafeKey, key)
	}
	for _, segment := range strings.Split(key, "/") {
		if segment == "" || segment == "." || segment == ".." {
			return "", fmt.Errorf("%w: %q", ErrUnsafeKey, key)
		}
	}
	p := filepath.Join(l.root, filepath.FromSlash(key))
	if !strings.HasPrefix(p, l.root+string(filepath.Separator)) {
		return "", fmt.Errorf("%w: %q", ErrUnsafeKey, key)
	}
	return p, nil
}

func (l *Local) Put(key string, r io.Reader) (int64, error) {
	p, err := l.path(key)
	if err != nil {
		return 0, err
	}
	if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
		return 0, err
	}
	f, err := os.CreateTemp(filepath.Dir(p), ".tmp-")
	if err != nil {
		return 0, err
	}
	n, copyErr := io.Copy(f, r)
	closeErr := f.Close()
	if err := errors.Join(copyErr, closeErr); err != nil {
		return 0, errors.Join(err, os.Remove(f.Name()))
	}
	if err := os.Rename(f.Name(), p); err != nil {
		return 0, errors.Join(err, os.Remove(f.Name()))
	}
	return n, nil
}

func (l *Local) Get(key string) (io.ReadCloser, error) {
	p, err := l.path(key)
	if err != nil {
		return nil, err
	}
	return os.Open(p)
}

func (l *Local) Delete(key string) error {
	p, err := l.path(key)
	if err != nil {
		return err
	}
	return os.Remove(p)
}

func (l *Local) Size(key string) (int64, error) {
	p, err := l.path(key)
	if err != nil {
		return 0, err
	}
	fi, err := os.Stat(p)
	if err != nil {
		return 0, err
	}
	return fi.Size(), nil
}
