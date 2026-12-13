package blobs

import (
	"database/sql"
	"errors"
	"fmt"
	"io/fs"
	"sort"
	"strings"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// Orphan is a stored file that no version row refers to.
type Orphan struct {
	Key     string
	Size    int64
	ModTime time.Time
}

// ErrNoListing means the storage backend cannot enumerate its files.
var ErrNoListing = errors.New("this storage backend cannot list its files")

// isBlobFile says whether a stored file is one the registry itself writes: a
// tarball, or the temporary file of a write that a crash cut short.
func isBlobFile(key string) bool {
	base := key[strings.LastIndex(key, "/")+1:]
	return strings.HasSuffix(base, ".tar.gz") || strings.HasPrefix(base, ".tmp-")
}

// FindOrphans lists the stored tarballs (and leftover temporary files) that no
// version row refers to, whether the row is live, deleted or yanked, and that
// were last written more than minAge before now. The age keeps a file that a
// publish is writing right now out of the list. Read-only.
func (s *Store) FindOrphans(now time.Time, minAge time.Duration) ([]Orphan, error) {
	lister, ok := s.backend.(storage.Lister)
	if !ok {
		return nil, ErrNoListing
	}
	known, err := s.db.ListTarballKeys()
	if err != nil {
		return nil, fmt.Errorf("list tarball keys: %w", err)
	}
	var out []Orphan
	err = lister.Walk(func(key string, size int64, mod time.Time) error {
		if isBlobFile(key) && !known[key] && now.Sub(mod) > minAge {
			out = append(out, Orphan{Key: key, Size: size, ModTime: mod})
		}
		return nil
	})
	if err != nil {
		return nil, fmt.Errorf("walk storage: %w", err)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Key < out[j].Key })
	return out, nil
}

// DeleteOrphan removes the file under o.Key. It takes the same per-key lock a
// publish and a delete take, then checks again, under the lock, that no row
// refers to the key and that the file is still older than minAge, so a publish
// that wrote or reused the file after the listing keeps it. It reports whether
// the file was removed.
func (s *Store) DeleteOrphan(o Orphan, now time.Time, minAge time.Duration) (bool, error) {
	lister, ok := s.backend.(storage.Lister)
	if !ok {
		return false, ErrNoListing
	}
	removed := false
	err := s.db.WithKeyLock(o.Key, func(tx *sql.Tx) error {
		n, err := s.db.CountVersionsWithKey(tx, o.Key)
		if err != nil || n > 0 {
			return err
		}
		mod, err := lister.ModTime(o.Key)
		if errors.Is(err, fs.ErrNotExist) {
			return nil
		}
		if err != nil {
			return err
		}
		if now.Sub(mod) <= minAge {
			return nil
		}
		if err := s.backend.Delete(o.Key); err != nil && !errors.Is(err, fs.ErrNotExist) {
			return err
		}
		removed = true
		return nil
	})
	return removed, err
}
