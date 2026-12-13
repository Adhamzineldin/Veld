// Package blobs stores package tarballs under the sha256 digest of their bytes.
//
// A blob is written once per digest and shared by every version whose bytes
// hash to it. Versions point at a blob through their tarball key. Writes,
// reference counts and removals for one key run under that key's database
// lock, so a publish and a delete of the last reference cannot interleave.
package blobs

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"regexp"

	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// Prefix is the key prefix of every content-addressed tarball.
const Prefix = "blobs/sha256/"

var (
	// ErrNotFound means no blob is stored under the key.
	ErrNotFound = errors.New("blob not found")
	// ErrCorrupt means the stored bytes do not match the recorded sha256 or size.
	ErrCorrupt = errors.New("blob does not match its recorded sha256 or size")
)

var hexDigest = regexp.MustCompile(`^[0-9a-f]{64}$`)

// Key returns the storage key of the blob with the given lower-case hex
// sha256 digest: blobs/sha256/<first two hex digits>/<digest>.tar.gz.
func Key(sha string) (string, error) {
	if !hexDigest.MatchString(sha) {
		return "", fmt.Errorf("sha256 %q is not a 64-character lower-case hex digest", sha)
	}
	return Prefix + sha[:2] + "/" + sha + ".tar.gz", nil
}

// Store keeps blobs in a storage backend and serialises their writes and
// removals through the database.
type Store struct {
	db      *db.DB
	backend storage.Backend
}

// New returns a Store over the given database and storage backend.
func New(d *db.DB, b storage.Backend) *Store {
	return &Store{db: d, backend: b}
}

// Commit makes sure the blob at key holds the bytes that open returns, whose
// sha256 must be sha, and runs insert in the same transaction that holds the
// key's lock. If anything fails, the blob is removed again when no live
// version references it, so a failed publish leaves no file behind.
func (s *Store) Commit(key, sha string, open func() (io.ReadCloser, error), insert func(tx *sql.Tx) error) error {
	err := s.db.WithKeyLock(key, func(tx *sql.Tx) error {
		if err := s.ensure(key, sha, open); err != nil {
			return err
		}
		return insert(tx)
	})
	if err != nil {
		if rerr := s.Release(key); rerr != nil {
			log.Printf("blob %s: cleanup after a failed commit: %v", key, rerr)
		}
	}
	return err
}

// ensure writes the blob unless a file with the right digest is already there.
// It must run under the key lock. The source is read once into memory (tarballs
// are capped at the upload limit) and checked against sha before anything is
// written, so bytes that do not match never reach the blob key.
func (s *Store) ensure(key, sha string, open func() (io.ReadCloser, error)) error {
	ok, err := s.holds(key, sha)
	if err != nil || ok {
		return err
	}
	src, err := open()
	if err != nil {
		return fmt.Errorf("open source for blob %s: %w", key, err)
	}
	defer src.Close()
	var buf bytes.Buffer
	if _, err := io.Copy(&buf, src); err != nil {
		return fmt.Errorf("read source for blob %s: %w", key, err)
	}
	sum := sha256.Sum256(buf.Bytes())
	if hex.EncodeToString(sum[:]) != sha {
		return fmt.Errorf("%w: source for %s", ErrCorrupt, key)
	}
	if _, err := s.backend.Put(key, bytes.NewReader(buf.Bytes())); err != nil {
		return fmt.Errorf("write blob %s: %w", key, err)
	}
	return nil
}

// holds reports whether the file under key exists and hashes to sha.
func (s *Store) holds(key, sha string) (bool, error) {
	rc, err := s.backend.Get(key)
	if errors.Is(err, fs.ErrNotExist) {
		return false, nil
	}
	if err != nil {
		return false, fmt.Errorf("open blob %s: %w", key, err)
	}
	defer rc.Close()
	h := sha256.New()
	if _, err := io.Copy(h, rc); err != nil {
		return false, fmt.Errorf("read blob %s: %w", key, err)
	}
	return hex.EncodeToString(h.Sum(nil)) == sha, nil
}

// Read returns the bytes stored under key after checking them against the
// recorded size and sha256. It reads the whole blob first, so nothing is sent
// to a client before the check passes. A mismatch is ErrCorrupt.
func (s *Store) Read(key, sha string, size int64) ([]byte, error) {
	rc, err := s.backend.Get(key)
	if errors.Is(err, fs.ErrNotExist) {
		return nil, ErrNotFound
	}
	if err != nil {
		return nil, fmt.Errorf("open blob %s: %w", key, err)
	}
	defer rc.Close()
	var buf bytes.Buffer
	h := sha256.New()
	n, err := io.Copy(io.MultiWriter(&buf, h), io.LimitReader(rc, size+1))
	if err != nil {
		return nil, fmt.Errorf("read blob %s: %w", key, err)
	}
	if n != size || hex.EncodeToString(h.Sum(nil)) != sha {
		return nil, fmt.Errorf("%w: %s", ErrCorrupt, key)
	}
	return buf.Bytes(), nil
}

// Release removes the blob at key if no live version references it. The check
// and the removal run under the key's lock.
func (s *Store) Release(key string) error {
	return s.db.WithKeyLock(key, func(tx *sql.Tx) error {
		return s.removeIfUnused(tx, key)
	})
}

// Retire runs mark in a transaction locked on lockKey that commits, then
// releases the blob under the key mark returns. mark returns "" when it retired
// nothing, and then nothing is released. The release key comes from mark, not
// from the caller, so a row that a migration repointed is released under its
// current key. The file goes only after the mark is committed, so a failure can
// leave an orphan file, never a live version without its file. A failed release
// is logged; the version is already deleted when Retire returns nil.
func (s *Store) Retire(lockKey string, mark func(tx *sql.Tx) (string, error)) error {
	var key string
	err := s.db.WithKeyLock(lockKey, func(tx *sql.Tx) error {
		var merr error
		key, merr = mark(tx)
		return merr
	})
	if err != nil || key == "" {
		return err
	}
	if err := s.Release(key); err != nil {
		log.Printf("blob %s: left in place after its version was deleted: %v", key, err)
	}
	return nil
}

// removeIfUnused deletes the file under key when no live version references
// it. It runs inside the locked transaction that decides.
func (s *Store) removeIfUnused(tx *sql.Tx, key string) error {
	n, err := s.db.CountLiveVersionsWithKey(tx, key)
	if err != nil {
		return fmt.Errorf("count references to %s: %w", key, err)
	}
	if n > 0 {
		return nil
	}
	if err := s.backend.Delete(key); err != nil && !errors.Is(err, fs.ErrNotExist) {
		log.Printf("blob %s is unreferenced but was not removed: %v", key, err)
	}
	return nil
}

// MigrateReport counts the outcome of MigrateLegacy.
type MigrateReport struct {
	Migrated int // versions now stored under their blob key
	Failed   int // versions left on their legacy key: missing or mismatched file, or a database error
	Skipped  int // versions removed or moved by someone else while the migration ran
}

// MigrateLegacy moves every live tarball stored under a legacy key to its blob
// key. Each file is verified against the version's sha256 before anything
// changes; a file that fails is counted in Failed and left alone. Order per
// version: write the blob, repoint the row and commit, then remove the legacy
// file. A crash at any step leaves a version that still serves, and running
// the migration again finishes the rest.
func (s *Store) MigrateLegacy(ctx context.Context) (MigrateReport, error) {
	var rep MigrateReport
	versions, err := s.db.ListLegacyVersions(Prefix)
	if err != nil {
		return rep, fmt.Errorf("list legacy versions: %w", err)
	}
	for _, v := range versions {
		if err := ctx.Err(); err != nil {
			return rep, err
		}
		if err := s.migrateOne(v); err != nil {
			if s.changedMeanwhile(v) {
				log.Printf("migrate blob: version %s of %s was changed during the run; skipped", v.Version, v.TarballKey)
				rep.Skipped++
				continue
			}
			log.Printf("migrate blob: version %s of %s left on its legacy key: %v", v.Version, v.TarballKey, err)
			rep.Failed++
			continue
		}
		rep.Migrated++
	}
	return rep, nil
}

// changedMeanwhile reports whether v is no longer live on its legacy key, for
// example because it was unpublished after the migration listed it. Such a
// version is not a failure: nothing is missing. When the row cannot be read the
// answer is false, so the version still counts as failed.
func (s *Store) changedMeanwhile(v *models.PackageVersion) bool {
	still, err := s.db.VersionHasKey(v.ID, v.TarballKey)
	return err == nil && !still
}

// errVersionMoved means the row changed while it was being migrated, for
// example because its version was deleted. Nothing is left behind: the blob
// written for it is released when the commit fails.
var errVersionMoved = errors.New("version changed during the migration")

// migrateOne moves one legacy version. It returns an error when the version is
// left where it was.
func (s *Store) migrateOne(v *models.PackageVersion) error {
	toKey, err := Key(v.TarballSHA)
	if err != nil {
		return err
	}
	ok, err := s.holds(v.TarballKey, v.TarballSHA)
	if err != nil {
		return err
	}
	if !ok {
		return fmt.Errorf("legacy file does not match its sha256")
	}
	open := func() (io.ReadCloser, error) { return s.backend.Get(v.TarballKey) }
	err = s.Commit(toKey, v.TarballSHA, open, func(tx *sql.Tx) error {
		moved, rerr := s.db.RepointVersionTx(tx, v.ID, v.TarballKey, toKey)
		if rerr != nil {
			return rerr
		}
		if !moved {
			return errVersionMoved
		}
		return nil
	})
	if err != nil {
		return err
	}
	if err := s.backend.Delete(v.TarballKey); err != nil && !errors.Is(err, fs.ErrNotExist) {
		log.Printf("legacy file %s was migrated but not removed: %v", v.TarballKey, err)
	}
	return nil
}

// PlanLegacy reports what MigrateLegacy would do, and writes nothing: neither
// the database nor the storage changes. Migrated counts the legacy versions
// whose file matches its sha256 and would move, Failed those that would be left
// where they are.
func (s *Store) PlanLegacy(ctx context.Context) (MigrateReport, error) {
	var rep MigrateReport
	versions, err := s.db.ListLegacyVersions(Prefix)
	if err != nil {
		return rep, fmt.Errorf("list legacy versions: %w", err)
	}
	for _, v := range versions {
		if err := ctx.Err(); err != nil {
			return rep, err
		}
		if _, err := Key(v.TarballSHA); err != nil {
			rep.Failed++
			continue
		}
		ok, err := s.holds(v.TarballKey, v.TarballSHA)
		if err != nil || !ok {
			log.Printf("migrate blob (dry run): version %s of %s would stay on its legacy key", v.Version, v.TarballKey)
			rep.Failed++
			continue
		}
		rep.Migrated++
	}
	return rep, nil
}
