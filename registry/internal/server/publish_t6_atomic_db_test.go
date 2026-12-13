package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

const serviceWithEverything = "\n[service]\nconsumes = [\"@acme/users\"]\n\n" +
	"[dependencies]\n\"@acme/base\" = \"^1.0\"\n\n" +
	"[check]\nbreaking = false\n\n[signatures]\n\"Users.get\" = \"sig-a\"\n"

// The version row, its service metadata, check result, signatures, dependency
// edges and the publish audit row are written by one publish.
func TestPublishWritesServiceMetadataCheckAndEdgesTogether(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	if r := publishVersion(t, e, owner, "orders", "1.0.0", serviceExtra); r.Status != http.StatusCreated {
		t.Fatalf("baseline publish: status %d, body %s", r.Status, r.Body)
	}
	r := publishVersion(t, e, owner, "orders", "1.1.0", serviceWithEverything)
	mustStatus(t, r, nil, http.StatusCreated, "publish with service metadata")
	var kind, status, consumes, signatures string
	err := e.DB().QueryRow(`SELECT kind, check_status, consumes, signatures FROM package_versions WHERE version = '1.1.0'`).
		Scan(&kind, &status, &consumes, &signatures)
	if err != nil {
		t.Fatal(err)
	}
	if kind != "service" || status != "passed" || consumes != `["@acme/users"]` || signatures != `{"Users.get":"sig-a"}` {
		t.Fatalf("stored row = %q %q %q %q", kind, status, consumes, signatures)
	}
	if n := count(t, e, `SELECT count(*) FROM package_dependencies d JOIN package_versions v ON v.id = d.version_id
		WHERE v.version = '1.1.0' AND d.dependency = '@acme/base'`); n != 1 {
		t.Fatalf("%d dependency edges, want 1", n)
	}
	if n := count(t, e, `SELECT count(*) FROM audit_events WHERE action = 'package.publish'`); n != 2 {
		t.Fatalf("%d publish audit rows, want 2", n)
	}
}

// When writing the dependency edges fails, the whole publish fails cleanly:
// no version row, no edge, no audit row and no blob file are left.
func TestPublishWithFailingEdgeInsertLeavesNothingBehind(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	for _, s := range []string{
		`CREATE FUNCTION refuse_edge() RETURNS trigger AS $$ BEGIN RAISE EXCEPTION 'edge refused'; END $$ LANGUAGE plpgsql`,
		`CREATE TRIGGER refuse_edge BEFORE INSERT ON package_dependencies FOR EACH ROW EXECUTE FUNCTION refuse_edge()`,
	} {
		if _, err := e.DB().Exec(s); err != nil {
			t.Fatal(err)
		}
	}
	r := publishVersion(t, e, owner, "orders", "1.0.0", serviceWithEverything)
	mustStatus(t, r, nil, http.StatusInternalServerError, "publish with a failing edge insert")
	for _, q := range []string{
		`SELECT count(*) FROM package_versions`,
		`SELECT count(*) FROM package_dependencies`,
		`SELECT count(*) FROM audit_events WHERE action = 'package.publish'`,
	} {
		if n := count(t, e, q); n != 0 {
			t.Fatalf("%s = %d, want 0", q, n)
		}
	}
	if files := blobFiles(t, e); len(files) != 0 {
		t.Fatalf("blob files %v, want none", files)
	}
}

// With VERSION_CHECK_ENFORCE on, a refused publish (422) stores nothing: no
// version, no blob, no audit row.
func TestEnforcedCheckRefusalStoresNothing(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) { c.EnforceVersionCheck = true })
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	publishVersion(t, e, owner, "orders", "1.0.0", serviceExtra)
	versions, blobsBefore := count(t, e, `SELECT count(*) FROM package_versions`), len(blobFiles(t, e))
	r := publishVersion(t, e, owner, "orders", "1.1.0", serviceExtra+"\n[check]\nbreaking = true\n")
	mustStatus(t, r, nil, http.StatusUnprocessableEntity, "breaking change without a major bump")
	if n := count(t, e, `SELECT count(*) FROM package_versions`); n != versions {
		t.Fatalf("%d version rows, want %d", n, versions)
	}
	if got := len(blobFiles(t, e)); got != blobsBefore {
		t.Fatalf("%d blob files, want %d", got, blobsBefore)
	}
	if n := count(t, e, `SELECT count(*) FROM audit_events WHERE action = 'package.publish'`); n != 1 {
		t.Fatalf("%d publish audit rows, want 1", n)
	}
}
