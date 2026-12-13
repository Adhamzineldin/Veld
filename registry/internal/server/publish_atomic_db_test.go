package server_test

import (
	"fmt"
	"net/http"
	"sync"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// count runs a COUNT query and returns the number.
func count(t *testing.T, e *servertest.Env, query string, args ...any) int {
	t.Helper()
	var n int
	if err := e.DB().QueryRow(query, args...).Scan(&n); err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	return n
}

// failAuditOf makes every insert of the given audit action fail, so a test can
// prove that the change next to the audit row is rolled back with it.
func failAuditOf(t *testing.T, e *servertest.Env, action string) {
	t.Helper()
	stmts := []string{
		`CREATE FUNCTION refuse_audit() RETURNS trigger AS $$ BEGIN RAISE EXCEPTION 'audit refused'; END $$ LANGUAGE plpgsql`,
		fmt.Sprintf(`CREATE TRIGGER refuse_audit BEFORE INSERT ON audit_events FOR EACH ROW WHEN (NEW.action = '%s') EXECUTE FUNCTION refuse_audit()`, action),
	}
	for _, s := range stmts {
		if _, err := e.DB().Exec(s); err != nil {
			t.Fatalf("%s: %v", s, err)
		}
	}
}

// A publish over the quota leaves no version row, no audit row, no blob file
// and no package row behind.
func TestQuotaRefusedPublishLeavesNothingBehind(t *testing.T) {
	e := servertest.Database(t)
	d1 := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")
	d2 := servertest.Tarball(t, "acme", "tool", "1.0.0", "model B { id: string }\n")
	e.StartWith(func(c *server.Config) { c.OrgQuotaBytes = int64(len(d1)) })
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	r, err := e.Publish(owner, "acme", "lib", "1.0.0", d1)
	mustStatus(t, r, err, http.StatusCreated, "first publish")

	r, err = e.Publish(owner, "acme", "tool", "1.0.0", d2)
	mustStatus(t, r, err, http.StatusForbidden, "publish over the quota")

	assertOnePublish(t, e)
	if n := count(t, e, `SELECT count(*) FROM packages`); n != 1 {
		t.Fatalf("%d package rows, want 1: the refused publish created a package", n)
	}
}

// assertOnePublish checks the state after exactly one successful publish.
func assertOnePublish(t *testing.T, e *servertest.Env) {
	t.Helper()
	if n := count(t, e, `SELECT count(*) FROM package_versions`); n != 1 {
		t.Fatalf("%d version rows, want 1", n)
	}
	if n := count(t, e, `SELECT count(*) FROM audit_events WHERE action = 'package.publish'`); n != 1 {
		t.Fatalf("%d publish audit rows, want 1", n)
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("blob files %v, want exactly the one blob of the stored version", files)
	}
}

// Two publishes of different packages race for the last bytes of the quota.
// Both pass the early check; the locked check inside the transaction lets one
// win and refuses the other, which leaves nothing behind.
func TestConcurrentPublishesRaceForTheQuota(t *testing.T) {
	e := servertest.Database(t)
	d1 := servertest.Tarball(t, "acme", "one", "1.0.0", "model A { id: string }\n")
	d2 := servertest.Tarball(t, "acme", "two", "1.0.0", "model B { id: string }\n")
	e.StartWith(func(c *server.Config) { c.OrgQuotaBytes = int64(max(len(d1), len(d2))) })
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")

	var wg sync.WaitGroup
	statuses := make([]int, 2)
	for i, p := range []struct {
		name string
		data []byte
	}{{"one", d1}, {"two", d2}} {
		wg.Add(1)
		go func() {
			defer wg.Done()
			r, err := e.Publish(owner, "acme", p.name, "1.0.0", p.data)
			if err != nil {
				t.Errorf("publish %s: %v", p.name, err)
			}
			statuses[i] = r.Status
		}()
	}
	wg.Wait()
	created, refused := 0, 0
	for _, s := range statuses {
		switch s {
		case http.StatusCreated:
			created++
		case http.StatusForbidden:
			refused++
		}
	}
	if created != 1 || refused != 1 {
		t.Fatalf("statuses %v, want one 201 and one 403", statuses)
	}
	assertOnePublish(t, e)
}

// An audit row that cannot be written rolls the whole publish back: no version
// row, no blob, and the version can be published again afterwards.
func TestPublishWithFailedAuditLeavesNothingBehind(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	failAuditOf(t, e, "package.publish")

	data := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")
	r, err := e.Publish(owner, "acme", "lib", "1.0.0", data)
	mustStatus(t, r, err, http.StatusInternalServerError, "publish with a failing audit")
	if n := count(t, e, `SELECT count(*) FROM package_versions`); n != 0 {
		t.Fatalf("%d version rows, want 0", n)
	}
	if n := count(t, e, `SELECT count(*) FROM audit_events WHERE action = 'package.publish'`); n != 0 {
		t.Fatalf("%d publish audit rows, want 0", n)
	}
	if files := blobFilesGone(t, e); len(files) != 0 {
		t.Fatalf("blob files %v, want none", files)
	}
}

// The tombstone and its audit row are one transaction: when the audit row
// cannot be written the version stays live and keeps its blob.
func TestUnpublishWithFailedAuditChangesNothing(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	data := e.PublishOK(owner, "acme", "lib", "1.0.0")
	failAuditOf(t, e, "version.delete")

	r, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil)
	mustStatus(t, r, err, http.StatusInternalServerError, "unpublish with a failing audit")
	if n := count(t, e, `SELECT count(*) FROM package_versions WHERE deleted_at IS NOT NULL`); n != 0 {
		t.Fatalf("%d tombstoned rows, want 0", n)
	}
	if got := downloadBytes(t, e, "1.0.0"); string(got) != string(data) {
		t.Fatal("download differs after a failed unpublish")
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("blob files %v, want the blob kept", files)
	}
}

// A successful publish and a successful unpublish each write exactly one audit row.
func TestPublishAndUnpublishWriteOneAuditRowEach(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	if n := count(t, e, `SELECT count(*) FROM audit_events WHERE action = 'package.publish'`); n != 1 {
		t.Fatalf("%d publish audit rows, want 1", n)
	}
	r, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil)
	mustStatus(t, r, err, http.StatusNoContent, "unpublish")
	if n := count(t, e, `SELECT count(*) FROM audit_events WHERE action = 'version.delete'`); n != 1 {
		t.Fatalf("%d unpublish audit rows, want 1", n)
	}
	if n := count(t, e, `SELECT count(*) FROM audit_events WHERE action = 'package.publish'`); n != 1 {
		t.Fatalf("%d publish audit rows after the unpublish, want still 1", n)
	}
	if files := blobFilesGone(t, e); len(files) != 0 {
		t.Fatalf("blob files %v after the only version was unpublished, want none", files)
	}
}

// Versions with identical bytes share one blob file, each counts its full size
// against the organization quota (the quota sums per live version, not per
// file), and deleting one keeps the other downloadable.
func TestIdenticalBytesShareABlobAndCountTwiceInTheQuota(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	orgID := e.CreateOrg(owner, "acme")
	data := e.PublishOK(owner, "acme", "lib", "1.0.0")
	// The API cannot publish identical bytes under two versions (the manifest
	// names the version), so the second row is written directly.
	if _, err := e.DB().Exec(`INSERT INTO package_versions(id, package_id, version, tarball_key, tarball_sha, tarball_size, manifest, published_by, published_at)
		SELECT 'twin-row', package_id, '1.0.1', tarball_key, tarball_sha, tarball_size, manifest, published_by, NOW()
		FROM package_versions WHERE version = '1.0.0'`); err != nil {
		t.Fatal(err)
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("blob files %v, want one shared file", files)
	}
	var used int64
	if err := e.DB().QueryRow(`SELECT COALESCE(SUM(v.tarball_size),0) FROM package_versions v JOIN packages p ON v.package_id = p.id
		WHERE p.org_id = $1 AND v.deleted_at IS NULL`, orgID).Scan(&used); err != nil {
		t.Fatal(err)
	}
	if used != int64(2*len(data)) {
		t.Fatalf("quota usage %d, want %d: identical bytes count once per live version", used, 2*len(data))
	}

	r, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil)
	mustStatus(t, r, err, http.StatusNoContent, "delete 1.0.0")
	if got := downloadBytes(t, e, "1.0.1"); string(got) != string(data) {
		t.Fatal("the surviving version lost its bytes")
	}
	if files := blobFiles(t, e); len(files) != 1 {
		t.Fatalf("blob files %v, want the shared blob kept", files)
	}
}
