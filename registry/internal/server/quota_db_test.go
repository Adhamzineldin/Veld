package server_test

import (
	"fmt"
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// The quota is per organization and counts the tarballs of every package in
// it. A publish that would pass the limit is refused with 403 and the used and
// limit bytes; deleting a version frees its bytes.
func TestOrgQuotaRefusesAndDeletingFreesSpace(t *testing.T) {
	e := servertest.Database(t)
	// Room for exactly three of these tarballs minus one byte: the third is refused
	// while the first is live, and fits once the first is deleted.
	d1 := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")
	d2 := servertest.Tarball(t, "acme", "tool", "1.0.0", "model B { id: string }\n")
	d3 := servertest.Tarball(t, "acme", "lib", "1.0.1", "model A { id: string }\n// v2\n")
	quota := int64(len(d1) + len(d2) + len(d3) - 1)
	e.StartWith(func(c *server.Config) { c.OrgQuotaBytes = quota })
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")

	for _, p := range []struct {
		name, version string
		data          []byte
	}{{"lib", "1.0.0", d1}, {"tool", "1.0.0", d2}} {
		r, err := e.Publish(owner, "acme", p.name, p.version, p.data)
		mustStatus(t, r, err, http.StatusCreated, "publish "+p.name)
	}

	r, err := e.Publish(owner, "acme", "lib", "1.0.1", d3)
	if err != nil {
		t.Fatal(err)
	}
	wantMsg := fmt.Sprintf("%d-byte limit", quota)
	if r.Status != http.StatusForbidden || !strings.Contains(string(r.Body), "quota exceeded") || !strings.Contains(string(r.Body), wantMsg) {
		t.Fatalf("over quota: status %d body %s, want 403 mentioning %q", r.Status, r.Body, wantMsg)
	}

	del, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil)
	mustStatus(t, del, err, http.StatusNoContent, "delete lib 1.0.0")
	r, err = e.Publish(owner, "acme", "lib", "1.0.1", d3)
	mustStatus(t, r, err, http.StatusCreated, "publish after the delete freed space")
}

func mustStatus(t *testing.T, r servertest.Response, err error, want int, what string) {
	t.Helper()
	if err != nil {
		t.Fatalf("%s: %v", what, err)
	}
	if r.Status != want {
		t.Fatalf("%s: status %d, want %d: %s", what, r.Status, want, r.Body)
	}
}

// A version that is already published answers 409, not the quota refusal, even
// when the organization is full: the version conflict is the more specific answer.
func TestRepublishIntoAFullOrgAnswersConflict(t *testing.T) {
	e := servertest.Database(t)
	d1 := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")
	d2 := servertest.Tarball(t, "acme", "tool", "1.0.0", "model B { id: string }\n")
	e.StartWith(func(c *server.Config) { c.OrgQuotaBytes = int64(len(d1) + len(d2)) })
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	for _, p := range []struct {
		name string
		data []byte
	}{{"lib", d1}, {"tool", d2}} {
		r, err := e.Publish(owner, "acme", p.name, "1.0.0", p.data)
		mustStatus(t, r, err, http.StatusCreated, "publish "+p.name)
	}

	r, err := e.Publish(owner, "acme", "lib", "1.0.0", d1)
	mustStatus(t, r, err, http.StatusConflict, "republish 1.0.0 into a full org")
	if !strings.Contains(string(r.Body), "already published") {
		t.Fatalf("republish body %s, want the already-published message", r.Body)
	}
}
