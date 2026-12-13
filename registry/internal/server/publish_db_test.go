package server_test

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io/fs"
	"net/http"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// outcome is one concurrent request: its status and, for a 201, the digest
// of the tarball the server accepted.
type outcome struct {
	status int
	sha    string
	err    error
}

func digest(b []byte) string {
	sum := sha256.Sum256(b)
	return hex.EncodeToString(sum[:])
}

// Twelve publishes of one version at once: exactly one is stored, the other
// eleven get 409, and the stored bytes are the winner's.
func TestConcurrentPublishKeepsOnlyTheWinner(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")

	const n = 12
	results := make([]outcome, n)
	tarballs := make([][]byte, n)
	for i := range tarballs {
		tarballs[i] = servertest.Tarball(t, "acme", "lib", "1.0.0", fmt.Sprintf("model A { id: string } // variant %d\n", i))
	}
	var wg sync.WaitGroup
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			data := tarballs[i]
			r, err := e.Publish(owner, "acme", "lib", "1.0.0", data)
			results[i] = outcome{status: r.Status, sha: digest(data), err: err}
		}(i)
	}
	wg.Wait()

	created, conflicts := 0, 0
	winner := ""
	for _, o := range results {
		if o.err != nil {
			t.Fatalf("publish request failed: %v", o.err)
		}
		switch o.status {
		case http.StatusCreated:
			created++
			winner = o.sha
		case http.StatusConflict:
			conflicts++
		default:
			t.Fatalf("unexpected publish status %d", o.status)
		}
	}
	if created != 1 || conflicts != n-1 {
		t.Fatalf("got %d created and %d conflicts, want 1 and %d", created, conflicts, n-1)
	}
	// Each loser removed its own upload: only the winner's blob is left. Blobs
	// are named by digest ("<sha256>.tar.gz"); stray temporary files do not end
	// in ".tar.gz", so only blob names count.
	stored := tarballNames(t, e.StorageDir())
	if len(stored) != 1 || stored[0] != winner+".tar.gz" {
		t.Fatalf("stored tarballs %v, want exactly the winner's blob %s.tar.gz", stored, winner)
	}

	dl, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/1.0.0/download", "", nil)
	if err != nil || dl.Status != http.StatusOK {
		t.Fatalf("download: status %d, err %v", dl.Status, err)
	}
	if got := digest(dl.Body); got != winner {
		t.Fatalf("stored tarball sha256 %s, want the winner's %s", got, winner)
	}
	if got := dl.Header.Get("X-Veld-SHA256"); got != winner {
		t.Fatalf("X-Veld-SHA256 %s, want %s", got, winner)
	}
}

// A deleted version answers 410 on download, cannot be published again under
// the same number, and is gone from the listing.
func TestDeletedVersionIsATombstone(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	e.PublishOK(owner, "acme", "lib", "1.1.0")

	del, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.1.0", owner.Token, nil)
	if err != nil || del.Status != http.StatusNoContent {
		t.Fatalf("delete: status %d, err %v", del.Status, err)
	}

	dl, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/1.1.0/download", "", nil)
	if err != nil || dl.Status != http.StatusGone {
		t.Fatalf("download of a deleted version: status %d, err %v, want 410", dl.Status, err)
	}

	again := servertest.Tarball(t, "acme", "lib", "1.1.0", "model B { id: string }\n")
	r, err := e.Publish(owner, "acme", "lib", "1.1.0", again)
	if err != nil || r.Status != http.StatusConflict {
		t.Fatalf("re-publish of a deleted version: status %d, err %v, want 409", r.Status, err)
	}

	list, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/versions", "", nil)
	if err != nil || list.Status != http.StatusOK {
		t.Fatalf("list versions: status %d, err %v", list.Status, err)
	}
	var versions []struct {
		Version string `json:"version"`
	}
	list.JSON(t, &versions)
	if len(versions) != 1 || versions[0].Version != "1.0.0" {
		t.Fatalf("versions listed after the delete: %+v, want only 1.0.0", versions)
	}

	info, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib", "", nil)
	if err != nil || info.Status != http.StatusOK {
		t.Fatalf("package info: status %d, err %v", info.Status, err)
	}
	var pkg struct {
		Versions []struct {
			Version string `json:"version"`
		} `json:"versions"`
	}
	info.JSON(t, &pkg)
	if len(pkg.Versions) != 1 || pkg.Versions[0].Version != "1.0.0" {
		t.Fatalf("package info lists %+v after the delete, want only 1.0.0", pkg.Versions)
	}
}

// Two deletes of the same version at once: one removes it, the other finds
// it already gone.
func TestConcurrentDeleteOfOneVersion(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")

	statuses := make([]int, 2)
	var wg sync.WaitGroup
	for i := range statuses {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			r, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil)
			if err != nil {
				statuses[i] = -1
				return
			}
			statuses[i] = r.Status
		}(i)
	}
	wg.Wait()

	deleted, notFound := 0, 0
	for _, s := range statuses {
		switch s {
		case http.StatusNoContent:
			deleted++
		case http.StatusNotFound:
			notFound++
		default:
			t.Fatalf("delete statuses %v: want one 204 and one 404", statuses)
		}
	}
	if deleted != 1 || notFound != 1 {
		t.Fatalf("delete statuses %v: want one 204 and one 404", statuses)
	}
}

// tarballNames lists every *.tar.gz file under dir, at any depth.
func tarballNames(t *testing.T, dir string) []string {
	t.Helper()
	var out []string
	err := filepath.WalkDir(dir, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if !d.IsDir() && strings.HasSuffix(d.Name(), ".tar.gz") {
			out = append(out, d.Name())
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	return out
}
