package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// A package visibility change and an org default visibility change are
// audited on the org with the previous and the new value. A refused request
// and a change to the value already set record nothing.
func TestVisibilityChangesAreAudited(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	member := e.Register("member@example.com", "member", "correct horse battery")
	e.AddMember(owner, "acme", "member", "member")
	e.PublishOK(owner, "acme", "pkg", "1.0.0")
	base := len(orgAudit(t, e, "acme"))

	const pkgPath, orgPath = "/api/v1/packages/acme/pkg", "/api/v1/orgs/acme"
	expectStatus(t, e, http.MethodPatch, pkgPath, member.Token, map[string]string{"visibility": "private"}, http.StatusForbidden)
	expectStatus(t, e, http.MethodPatch, orgPath, member.Token, map[string]string{"default_visibility": "private"}, http.StatusForbidden)
	expectStatus(t, e, http.MethodPatch, pkgPath, owner.Token, map[string]string{"visibility": "secret"}, http.StatusBadRequest)
	// Same value as now: allowed, but nothing changed, so nothing is recorded.
	expectStatus(t, e, http.MethodPatch, pkgPath, owner.Token, map[string]string{"visibility": "public"}, http.StatusOK)
	expectStatus(t, e, http.MethodPatch, orgPath, owner.Token, map[string]string{"default_visibility": "public"}, http.StatusOK)
	if rows := orgAudit(t, e, "acme"); len(rows) != base {
		t.Fatalf("refused or unchanged requests recorded %d rows: %+v", len(rows)-base, rows[base:])
	}

	expectStatus(t, e, http.MethodPatch, pkgPath, owner.Token, map[string]string{"visibility": "private"}, http.StatusOK)
	expectStatus(t, e, http.MethodPatch, orgPath, owner.Token, map[string]string{"default_visibility": "private"}, http.StatusOK)
	rows := orgAudit(t, e, "acme")
	if len(rows) != base+2 {
		t.Fatalf("%d rows, want %d: %+v", len(rows), base+2, rows)
	}
	wantRow(t, rows[base], "package.visibility", "owner", "@acme/pkg")
	if rows[base].Detail["visibility"] != "private" || rows[base].Detail["previous"] != "public" {
		t.Fatalf("package detail = %v", rows[base].Detail)
	}
	wantRow(t, rows[base+1], "org.default_visibility", "owner", "acme")
	if rows[base+1].Detail["visibility"] != "private" || rows[base+1].Detail["previous"] != "public" {
		t.Fatalf("org detail = %v", rows[base+1].Detail)
	}
}
