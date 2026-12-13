package server_test

import (
	"database/sql"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/blobs"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// writeStray writes a file under the storage root and ages it.
func writeStray(t *testing.T, e *servertest.Env, key string, age time.Duration) string {
	t.Helper()
	p := filepath.Join(e.StorageDir(), filepath.FromSlash(key))
	if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(p, []byte("stray bytes"), 0o644); err != nil {
		t.Fatal(err)
	}
	when := time.Now().Add(-age)
	if err := os.Chtimes(p, when, when); err != nil {
		t.Fatal(err)
	}
	return p
}

func exists(p string) bool { _, err := os.Stat(p); return err == nil }

// The command lists by default and deletes only when told to; it never touches
// a file a live, yanked or deleted version row refers to, nor a young file.
func TestOrphanBlobsListsByDefaultAndDeletesOnlyWhenTold(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0") // live
	e.PublishOK(owner, "acme", "lib", "1.1.0") // will be yanked
	e.PublishOK(owner, "acme", "lib", "1.2.0") // will be deleted
	if _, err := e.DB().Exec(`UPDATE package_versions SET yanked_at = NOW() WHERE version = '1.1.0'`); err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE package_versions SET deleted_at = NOW() WHERE version = '1.2.0'`); err != nil {
		t.Fatal(err)
	}
	live, _ := publishedKeys(t, e, "1.0.0")

	orphan := writeStray(t, e, "blobs/sha256/ab/ab"+repeat("0", 62)+".tar.gz", 3*time.Hour)
	tmp := writeStray(t, e, "blobs/sha256/cd/.tmp-12345", 2*time.Hour)
	young := writeStray(t, e, "blobs/sha256/ef/ef"+repeat("1", 62)+".tar.gz", 5*time.Minute)
	other := writeStray(t, e, "notes.txt", 5*time.Hour) // not a tarball: never listed

	rep, err := server.OrphanBlobs(e.DSN(), e.StorageDir(), time.Hour, false)
	if err != nil {
		t.Fatal(err)
	}
	if len(rep.Orphans) != 2 || rep.Bytes != 2*int64(len("stray bytes")) || rep.Deleted != 0 {
		t.Fatalf("list: %+v", rep)
	}
	for _, p := range []string{orphan, tmp, young, other, filepath.Join(e.StorageDir(), filepath.FromSlash(live))} {
		if !exists(p) {
			t.Fatalf("listing removed %s", p)
		}
	}

	rep, err = server.OrphanBlobs(e.DSN(), e.StorageDir(), time.Hour, true)
	if err != nil {
		t.Fatal(err)
	}
	if rep.Deleted != 2 {
		t.Fatalf("delete: %+v", rep)
	}
	if exists(orphan) || exists(tmp) {
		t.Fatal("orphans were not deleted")
	}
	for _, p := range []string{young, other, filepath.Join(e.StorageDir(), filepath.FromSlash(live))} {
		if !exists(p) {
			t.Fatalf("delete removed %s", p)
		}
	}
	// The yanked and deleted versions' rows keep their keys, so their files stay
	// unless a row never held them: every published file is still there.
	if got := len(blobFiles(t, e)); got < 3 {
		t.Fatalf("published blobs removed: %d files left", got)
	}
}

func repeat(s string, n int) string {
	out := ""
	for i := 0; i < n; i++ {
		out += s
	}
	return out
}

// The delete step re-checks under the blob's lock: a file that gained a
// version row after the listing is kept, and a delete waits for a publish that
// holds the same lock instead of racing it.
func TestDeleteOrphanRechecksAndTakesTheBlobLock(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	key, _ := publishedKeys(t, e, "1.0.0")
	p := filepath.Join(e.StorageDir(), filepath.FromSlash(key))
	old := time.Now().Add(-5 * time.Hour)
	if err := os.Chtimes(p, old, old); err != nil {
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

	// A stale listing entry for a file that now has a row: kept.
	removed, err := store.DeleteOrphan(blobs.Orphan{Key: key}, time.Now(), time.Hour)
	if err != nil || removed || !exists(p) {
		t.Fatalf("referenced file: removed=%v err=%v exists=%v", removed, err, exists(p))
	}

	// An orphan whose key is locked by a publish waits for it.
	stray := "blobs/sha256/ab/ab" + repeat("2", 62) + ".tar.gz"
	sp := writeStray(t, e, stray, 5*time.Hour)
	release := make(chan struct{})
	locked := make(chan struct{})
	go func() {
		_ = d.WithKeyLock(stray, func(*sql.Tx) error {
			close(locked)
			<-release
			return nil
		})
	}()
	<-locked
	done := make(chan bool, 1)
	go func() {
		ok, _ := store.DeleteOrphan(blobs.Orphan{Key: stray}, time.Now(), time.Hour)
		done <- ok
	}()
	select {
	case <-done:
		t.Fatal("DeleteOrphan did not wait for the blob lock")
	case <-time.After(500 * time.Millisecond):
	}
	if !exists(sp) {
		t.Fatal("file removed while the lock was held")
	}
	close(release)
	if ok := <-done; !ok || exists(sp) {
		t.Fatalf("after the lock was released: removed=%v exists=%v", ok, exists(sp))
	}
}
