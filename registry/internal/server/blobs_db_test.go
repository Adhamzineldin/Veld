package server_test

import (
	"bytes"
	"context"
	"database/sql"
	"fmt"
	"io"
	"io/fs"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/blobs"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// publishedKeys returns the tarball key and sha256 recorded for a version.
func publishedKeys(t *testing.T, e *servertest.Env, version string) (string, string) {
	t.Helper()
	var key, sha string
	if err := e.DB().QueryRow(
		`SELECT tarball_key, tarball_sha FROM package_versions WHERE version = $1 AND deleted_at IS NULL`, version,
	).Scan(&key, &sha); err != nil {
		t.Fatalf("read tarball key of %s: %v", version, err)
	}
	return key, sha
}

// blobFiles lists every file under the blob directory of the test server.
func blobFiles(t *testing.T, e *servertest.Env) []string {
	t.Helper()
	var out []string
	root := filepath.Join(e.StorageDir(), "blobs")
	err := filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if !d.IsDir() {
			out = append(out, d.Name())
		}
		return nil
	})
	if err != nil && !os.IsNotExist(err) {
		t.Fatal(err)
	}
	return out
}

// moveToLegacy puts the version's file under a pre-blob key and points the row
// at it, as an older server would have stored it.
func moveToLegacy(t *testing.T, e *servertest.Env, version string) string {
	t.Helper()
	key, _ := publishedKeys(t, e, version)
	legacy := fmt.Sprintf("acme/lib/%s-legacy.tar.gz", version)
	dst := filepath.Join(e.StorageDir(), filepath.FromSlash(legacy))
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(filepath.Join(e.StorageDir(), filepath.FromSlash(key)), dst); err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE package_versions SET tarball_key = $1 WHERE version = $2`, legacy, version); err != nil {
		t.Fatal(err)
	}
	return legacy
}

// downloadBytes fetches a version and fails the test unless it is served.
func downloadBytes(t *testing.T, e *servertest.Env, version string) []byte {
	t.Helper()
	r, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/"+version+"/download", "", nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("download %s: status %d, err %v", version, r.Status, err)
	}
	return r.Body
}

// Publishing stores the tarball under its sha256 digest and the row points at it.
func TestPublishStoresTheBlobAtItsDigest(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	data := e.PublishOK(owner, "acme", "lib", "1.0.0")

	key, sha := publishedKeys(t, e, "1.0.0")
	want, err := blobs.Key(digest(data))
	if err != nil || key != want || sha != digest(data) {
		t.Fatalf("row key %q sha %q, want key %q sha %q (err %v)", key, sha, want, digest(data), err)
	}
	if files := blobFiles(t, e); len(files) != 1 || files[0] != digest(data)+".tar.gz" {
		t.Fatalf("blob files %v, want one file named by its digest", files)
	}
	if got := downloadBytes(t, e, "1.0.0"); string(got) != string(data) {
		t.Fatal("download returned different bytes than were published")
	}
}

// Two versions that point at one blob share one file, and deleting one of them
// keeps the file for the other. Deleting the last one removes it.
func TestDeleteKeepsABlobSharedByAnotherVersion(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	key, sha := publishedKeys(t, e, "1.0.0")
	// The API refuses identical bytes under two versions (the manifest pins the
	// version), so the second row is written directly.
	if _, err := e.DB().Exec(`INSERT INTO package_versions(id, package_id, version, tarball_key, tarball_sha, tarball_size, manifest, published_by, published_at)
		SELECT 'shared-row', package_id, '1.0.1', tarball_key, tarball_sha, tarball_size, manifest, published_by, NOW()
		FROM package_versions WHERE version = '1.0.0'`); err != nil {
		t.Fatal(err)
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("blob files %v, want one shared file for %s", files, sha)
	}

	del, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.1", owner.Token, nil)
	if err != nil || del.Status != http.StatusNoContent {
		t.Fatalf("delete 1.0.1: status %d, err %v", del.Status, err)
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("after deleting one of two versions, blob files %v, want the shared file kept", files)
	}
	downloadBytes(t, e, "1.0.0")

	del, err = e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil)
	if err != nil || del.Status != http.StatusNoContent {
		t.Fatalf("delete 1.0.0: status %d, err %v", del.Status, err)
	}
	if files := blobFilesGone(t, e); len(files) != 0 {
		t.Fatalf("after the last reference is gone, blob files %v, want none (key %s)", files, key)
	}
}

// Identical uploads at once: one wins, the rest get 409, and the winner's blob
// survives the losers' cleanup, so the download is still served.
func TestConcurrentIdenticalUploadsKeepTheBlob(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	data := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")

	const n = 8
	statuses := make([]int, n)
	var wg sync.WaitGroup
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			r, err := e.Publish(owner, "acme", "lib", "1.0.0", data)
			if err != nil {
				statuses[i] = -1
				return
			}
			statuses[i] = r.Status
		}(i)
	}
	wg.Wait()
	created := 0
	for _, s := range statuses {
		switch s {
		case http.StatusCreated:
			created++
		case http.StatusConflict:
		default:
			t.Fatalf("publish statuses %v: unexpected %d", statuses, s)
		}
	}
	if created != 1 {
		t.Fatalf("publish statuses %v: want exactly one 201", statuses)
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("blob files %v, want the winner's blob", files)
	}
	if got := downloadBytes(t, e, "1.0.0"); string(got) != string(data) {
		t.Fatal("download after identical uploads returned different bytes")
	}
}

// A blob whose bytes no longer match the recorded sha256 is refused with a 500
// and the corrupt bytes are never sent.
func TestCorruptBlobIsRefused(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	key, _ := publishedKeys(t, e, "1.0.0")

	corrupt := []byte("corrupted by a disk error, not a tarball")
	if err := os.WriteFile(filepath.Join(e.StorageDir(), filepath.FromSlash(key)), corrupt, 0o644); err != nil {
		t.Fatal(err)
	}
	r, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/1.0.0/download", "", nil)
	if err != nil || r.Status != http.StatusInternalServerError {
		t.Fatalf("download of a corrupt blob: status %d, err %v, want 500", r.Status, err)
	}
	if strings.Contains(string(r.Body), string(corrupt)) {
		t.Fatal("the corrupt bytes were sent")
	}
}

// A version whose file is still on a legacy key downloads and deletes as before.
func TestLegacyKeyStillServesAndDeletes(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	data := e.PublishOK(owner, "acme", "lib", "1.0.0")
	legacy := moveToLegacy(t, e, "1.0.0")

	if got := downloadBytes(t, e, "1.0.0"); string(got) != string(data) {
		t.Fatal("legacy download returned different bytes")
	}
	del, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil)
	if err != nil || del.Status != http.StatusNoContent {
		t.Fatalf("delete legacy version: status %d, err %v", del.Status, err)
	}
	if _, err := os.Stat(filepath.Join(e.StorageDir(), filepath.FromSlash(legacy))); !os.IsNotExist(err) {
		t.Fatalf("legacy file after delete: err %v, want it removed", err)
	}
}

// The migration moves verified legacy files to blob keys, leaves a mismatched
// one alone, and does nothing when run again.
func TestMigrateLegacyFilesToBlobKeys(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	good1 := e.PublishOK(owner, "acme", "lib", "1.0.0")
	good2 := e.PublishOK(owner, "acme", "lib", "1.0.1")
	e.PublishOK(owner, "acme", "lib", "1.0.2")
	legacy1 := moveToLegacy(t, e, "1.0.0")
	legacy2 := moveToLegacy(t, e, "1.0.1")
	badLegacy := moveToLegacy(t, e, "1.0.2")
	if err := os.WriteFile(filepath.Join(e.StorageDir(), filepath.FromSlash(badLegacy)), []byte("junk"), 0o644); err != nil {
		t.Fatal(err)
	}

	d, err := db.Open(e.DSN())
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	backend, err := storage.NewLocal(e.StorageDir())
	if err != nil {
		t.Fatal(err)
	}
	store := blobs.New(d, backend)

	rep, err := store.MigrateLegacy(context.Background())
	if err != nil || rep.Migrated != 2 || rep.Failed != 1 {
		t.Fatalf("first run: report %+v, err %v; want 2 migrated and 1 failed", rep, err)
	}
	for version, data := range map[string][]byte{"1.0.0": good1, "1.0.1": good2} {
		key, _ := publishedKeys(t, e, version)
		if want, _ := blobs.Key(digest(data)); key != want {
			t.Fatalf("%s points at %s, want %s", version, key, want)
		}
		if got := downloadBytes(t, e, version); string(got) != string(data) {
			t.Fatalf("%s: download after migration returned different bytes", version)
		}
	}
	if key, _ := publishedKeys(t, e, "1.0.2"); key != badLegacy {
		t.Fatalf("mismatched version moved to %s, want it left on %s", key, badLegacy)
	}

	for _, legacy := range []string{legacy1, legacy2} {
		if _, err := os.Stat(filepath.Join(e.StorageDir(), filepath.FromSlash(legacy))); !os.IsNotExist(err) {
			t.Fatalf("legacy file %s after migration: err %v, want it removed", legacy, err)
		}
	}
	again, err := store.MigrateLegacy(context.Background())
	if err != nil || again.Migrated != 0 || again.Failed != 1 {
		t.Fatalf("second run: report %+v, err %v; want nothing migrated and the mismatch still failed", again, err)
	}
}

// A legacy file whose blob already exists is verified, repointed and removed,
// and the blob is kept: this is the state a crash leaves behind.
func TestMigrateWhenTheBlobAlreadyExists(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	data := e.PublishOK(owner, "acme", "lib", "1.0.0")
	key, _ := publishedKeys(t, e, "1.0.0")
	legacy := "acme/lib/1.0.0-copy.tar.gz"
	copied, err := os.ReadFile(filepath.Join(e.StorageDir(), filepath.FromSlash(key)))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(e.StorageDir(), "acme", "lib"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(e.StorageDir(), "acme", "lib", "1.0.0-copy.tar.gz"), copied, 0o644); err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE package_versions SET tarball_key = $1 WHERE version = '1.0.0'`, legacy); err != nil {
		t.Fatal(err)
	}

	store, d := migrationStore(t, e)
	defer d.Close()
	rep, err := store.MigrateLegacy(context.Background())
	if err != nil || rep.Migrated != 1 || rep.Failed != 0 {
		t.Fatalf("migration: report %+v, err %v; want 1 migrated", rep, err)
	}
	if got, _ := publishedKeys(t, e, "1.0.0"); got != key {
		t.Fatalf("row points at %s, want the existing blob %s", got, key)
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("blob files %v, want the one blob kept", files)
	}
	if _, err := os.Stat(filepath.Join(e.StorageDir(), "acme", "lib", "1.0.0-copy.tar.gz")); !os.IsNotExist(err) {
		t.Fatalf("legacy copy after migration: err %v, want it removed", err)
	}
	if got := downloadBytes(t, e, "1.0.0"); string(got) != string(data) {
		t.Fatal("download after migration returned different bytes")
	}
}

// Two commits of the same bytes, for two versions, write the blob once and
// read the source once: the second commit finds the blob already there.
func TestCommitSharesOneBlobBetweenVersions(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	var pkgID string
	if err := e.DB().QueryRow(`SELECT id FROM packages LIMIT 1`).Scan(&pkgID); err != nil {
		t.Fatal(err)
	}

	store, d := migrationStore(t, e)
	defer d.Close()
	data := []byte("bytes committed twice for two versions")
	sha := digest(data)
	key, err := blobs.Key(sha)
	if err != nil {
		t.Fatal(err)
	}
	reads := 0
	open := func() (io.ReadCloser, error) {
		reads++
		return io.NopCloser(bytes.NewReader(data)), nil
	}
	for i, version := range []string{"2.0.0", "2.0.1"} {
		pv := &models.PackageVersion{
			ID: fmt.Sprintf("commit-row-%d", i), PackageID: pkgID, Version: version,
			TarballKey: key, TarballSHA: sha, TarballSize: int64(len(data)),
			Manifest: "{}", PublishedBy: owner.UserID, PublishedAt: time.Now().UTC(),
		}
		err := store.Commit(key, sha, open, func(tx *sql.Tx) error {
			return d.InsertPackageVersionTx(tx, pv)
		})
		if err != nil {
			t.Fatalf("commit of %s: %v", version, err)
		}
	}
	if reads != 1 {
		t.Fatalf("the source was read %d times, want once", reads)
	}
	if files := blobFiles(t, e); len(files) != 2 || !containsName(files, digest(data)+".tar.gz") {
		t.Fatalf("blob files %v, want the 1.0.0 blob and the one shared blob", files)
	}
	var rows int
	if err := e.DB().QueryRow(`SELECT count(*) FROM package_versions WHERE tarball_key = $1`, key).Scan(&rows); err != nil || rows != 2 {
		t.Fatalf("rows on the blob: %d, err %v, want 2", rows, err)
	}
}

// migrationStore opens the test database the way the server does and returns a
// blob store over the test server's storage directory.
func migrationStore(t *testing.T, e *servertest.Env) (*blobs.Store, *db.DB) {
	t.Helper()
	d, err := db.Open(e.DSN())
	if err != nil {
		t.Fatal(err)
	}
	backend, err := storage.NewLocal(e.StorageDir())
	if err != nil {
		t.Fatal(err)
	}
	return blobs.New(d, backend), d
}

func containsName(list []string, want string) bool {
	for _, s := range list {
		if s == want {
			return true
		}
	}
	return false
}

// An unpublish that read a legacy key before the migration moved the version
// must release the blob the row points at once the tombstone commits. The
// stale key is passed in on purpose: it is what the handler held.
func TestRetireReleasesTheBlobTheRowPointsAtAfterAMigration(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	legacy := moveToLegacy(t, e, "1.0.0")

	d, err := db.Open(e.DSN())
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	backend, err := storage.NewLocal(e.StorageDir())
	if err != nil {
		t.Fatal(err)
	}
	store := blobs.New(d, backend)
	if rep, err := store.MigrateLegacy(context.Background()); err != nil || rep.Migrated != 1 {
		t.Fatalf("migrate: report %+v, err %v; want 1 migrated", rep, err)
	}
	var pkgID string
	if err := e.DB().QueryRow(`SELECT id FROM packages WHERE name = 'lib'`).Scan(&pkgID); err != nil {
		t.Fatal(err)
	}

	err = store.Retire(legacy, func(tx *sql.Tx) (string, error) {
		key, _, merr := d.TombstonePackageVersionTx(tx, pkgID, "1.0.0", db.AuditEntry{Target: "t"})
		return key, merr
	})
	if err != nil {
		t.Fatalf("Retire: %v", err)
	}
	if left := blobFilesGone(t, e); len(left) != 0 {
		t.Fatalf("blob files after the only version was unpublished: %v, want none", left)
	}
}

// hookBackend runs once, just before the first read of a key, so a test can
// change the world between the migration listing a version and reading it.
type hookBackend struct {
	storage.Backend
	once sync.Once
	hook func()
}

func (h *hookBackend) Get(key string) (io.ReadCloser, error) {
	h.once.Do(h.hook)
	return h.Backend.Get(key)
}

// A version unpublished while the migration runs is skipped, not counted as a
// failure: nothing is missing, the version was removed on purpose.
func TestMigrateSkipsAVersionDeletedMidRun(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	legacy := moveToLegacy(t, e, "1.0.0")

	d, err := db.Open(e.DSN())
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	local, err := storage.NewLocal(e.StorageDir())
	if err != nil {
		t.Fatal(err)
	}
	backend := &hookBackend{Backend: local, hook: func() {
		if _, err := e.DB().Exec(`UPDATE package_versions SET deleted_at = now() WHERE version = '1.0.0'`); err != nil {
			t.Error(err)
		}
		if err := os.Remove(filepath.Join(e.StorageDir(), filepath.FromSlash(legacy))); err != nil {
			t.Error(err)
		}
	}}
	rep, err := blobs.New(d, backend).MigrateLegacy(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if rep.Failed != 0 || rep.Migrated != 0 || rep.Skipped != 1 {
		t.Fatalf("report %+v; want the deleted version skipped, none failed or migrated", rep)
	}
}

// A file that really is missing for a live version is still a failure.
func TestMigrateStillFailsAMissingFileOfALiveVersion(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	legacy := moveToLegacy(t, e, "1.0.0")
	if err := os.Remove(filepath.Join(e.StorageDir(), filepath.FromSlash(legacy))); err != nil {
		t.Fatal(err)
	}
	d, err := db.Open(e.DSN())
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	local, err := storage.NewLocal(e.StorageDir())
	if err != nil {
		t.Fatal(err)
	}
	rep, err := blobs.New(d, local).MigrateLegacy(context.Background())
	if err != nil || rep.Failed != 1 || rep.Skipped != 0 {
		t.Fatalf("report %+v, err %v; want one failure", rep, err)
	}
}

// blobFilesGone lists the blob files once removed ones have settled. On
// Windows a deleted file stays listed under a temporary name for a moment
// while a scanner or indexer still holds a handle on it; it is gone for good
// within that time. A file that really stays is still reported.
func blobFilesGone(t *testing.T, e *servertest.Env) []string {
	t.Helper()
	files := blobFiles(t, e)
	for end := time.Now().Add(5 * time.Second); len(files) > 0 && time.Now().Before(end); {
		time.Sleep(50 * time.Millisecond)
		files = blobFiles(t, e)
	}
	return files
}
