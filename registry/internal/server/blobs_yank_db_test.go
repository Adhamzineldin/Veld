package server_test

import (
	"bytes"
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// Two versions share one blob (identical bytes). Yanking one and deleting the
// other must not remove the blob: the yanked version still downloads by its
// exact version, with the bytes that were published, and the blob goes only
// when its last version is deleted.
func TestYankedVersionKeepsTheBlobItSharesWithADeletedVersion(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	data := e.PublishOK(owner, "acme", "lib", "1.0.0")
	// The API refuses identical bytes under two versions (the manifest pins the
	// version), so the second row is written directly, as the blob tests do.
	if _, err := e.DB().Exec(`INSERT INTO package_versions(id, package_id, version, tarball_key, tarball_sha, tarball_size, manifest, published_by, published_at)
		SELECT 'shared-row', package_id, '1.0.1', tarball_key, tarball_sha, tarball_size, manifest, published_by, NOW()
		FROM package_versions WHERE version = '1.0.0'`); err != nil {
		t.Fatal(err)
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("blob files %v, want one shared file", files)
	}

	expectStatus(t, e, http.MethodPost, "/api/v1/packages/acme/lib/1.0.1/yank", owner.Token, map[string]string{"reason": "bad build"}, http.StatusOK)
	expectStatus(t, e, http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil, http.StatusNoContent)

	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("after deleting one version, blob files %v, want the shared file kept for the yanked one", files)
	}
	if got := downloadBytes(t, e, "1.0.1"); !bytes.Equal(got, data) {
		t.Fatal("the yanked version downloaded different bytes")
	}
	if v := versionsOf(t, e, owner.Token); !v["1.0.1"].Yanked || v["1.0.0"].Version != "" {
		t.Fatalf("listing = %+v, want 1.0.1 yanked and 1.0.0 gone", v)
	}

	expectStatus(t, e, http.MethodDelete, "/api/v1/packages/acme/lib/1.0.1", owner.Token, nil, http.StatusNoContent)
	if files := blobFilesGone(t, e); len(files) != 0 {
		t.Fatalf("after the last version is deleted, blob files %v, want none", files)
	}
}
