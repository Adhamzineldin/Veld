package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// expectStatus sends one request and fails the test unless the status is want.
func expectStatus(t *testing.T, e *servertest.Env, method, path, token string, body any, want int) {
	t.Helper()
	r, err := e.Do(method, path, token, body)
	if err != nil {
		t.Fatal(err)
	}
	if r.Status != want {
		t.Fatalf("%s %s: status %d, want %d: %s", method, path, r.Status, want, r.Body)
	}
}

// The organization's default visibility applies to packages published after
// the change; packages already there keep their own visibility.
func TestOrgDefaultVisibilityAppliesToNewPackages(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	acme := e.CreateOrg(owner, "acme")
	other := e.CreateOrg(owner, "other")
	member := e.Register("member@example.com", "member", "correct horse battery")
	e.AddMember(owner, "acme", "member", "member")
	e.PublishOK(owner, "acme", "old", "1.0.0")

	const orgPath = "/api/v1/orgs/acme"
	expectStatus(t, e, http.MethodPatch, orgPath, member.Token, map[string]string{"default_visibility": "private"}, http.StatusForbidden)
	expectStatus(t, e, http.MethodPatch, orgPath, owner.Token, map[string]string{"default_visibility": "secret"}, http.StatusBadRequest)
	expectStatus(t, e, http.MethodPatch, orgPath, owner.Token, map[string]string{}, http.StatusBadRequest)
	wrongOrg, _ := e.CreateAPIToken(owner.Token, map[string]any{"name": "other-org", "scopes": []string{"admin", "write"}, "org_id": other})
	expectStatus(t, e, http.MethodPatch, orgPath, wrongOrg, map[string]string{"default_visibility": "private"}, http.StatusNotFound)
	readOnly, _ := e.CreateAPIToken(owner.Token, map[string]any{"name": "ro", "scopes": []string{"read"}})
	expectStatus(t, e, http.MethodPatch, orgPath, readOnly, map[string]string{"default_visibility": "private"}, http.StatusForbidden)

	adminTok, _ := e.CreateAPIToken(owner.Token, map[string]any{"name": "adm", "scopes": []string{"admin", "write"}, "org_id": acme})
	expectStatus(t, e, http.MethodPatch, orgPath, adminTok, map[string]string{"default_visibility": "private"}, http.StatusOK)
	expectStatus(t, e, http.MethodPatch, orgPath, owner.Token, map[string]string{"default_visibility": "private"}, http.StatusOK)
	e.PublishOK(owner, "acme", "new", "1.0.0")

	expectStatus(t, e, http.MethodGet, "/api/v1/packages/acme/new", "", nil, http.StatusNotFound)
	expectStatus(t, e, http.MethodGet, "/api/v1/packages/acme/old", "", nil, http.StatusOK)
}

// A package's visibility can be set by an owner or admin. A caller who cannot
// see a private package gets 404; a member who can see it gets 403.
func TestPackageVisibilityPatchRules(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	acme := e.CreateOrg(owner, "acme")
	otherOrg := e.CreateOrg(owner, "other")
	member := e.Register("member@example.com", "member", "correct horse battery")
	e.AddMember(owner, "acme", "member", "member")
	admin := e.Register("admin@example.com", "admin", "correct horse battery")
	e.AddMember(owner, "acme", "admin", "admin")
	stranger := e.Register("stranger@example.com", "stranger", "correct horse battery")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	const path = "/api/v1/packages/acme/lib"
	setVis := func(v string) map[string]string { return map[string]string{"visibility": v} }

	expectStatus(t, e, http.MethodPatch, path, member.Token, setVis("private"), http.StatusForbidden)
	expectStatus(t, e, http.MethodPatch, path, stranger.Token, setVis("private"), http.StatusForbidden)
	expectStatus(t, e, http.MethodPatch, path, owner.Token, setVis("hidden"), http.StatusBadRequest)
	wrongOrg, _ := e.CreateAPIToken(owner.Token, map[string]any{"name": "other-org", "scopes": []string{"write"}, "org_id": otherOrg})
	expectStatus(t, e, http.MethodPatch, path, wrongOrg, setVis("private"), http.StatusNotFound)
	readOnly, _ := e.CreateAPIToken(owner.Token, map[string]any{"name": "ro", "scopes": []string{"read"}})
	expectStatus(t, e, http.MethodPatch, path, readOnly, setVis("private"), http.StatusForbidden)

	writeTok, _ := e.CreateAPIToken(owner.Token, map[string]any{"name": "w", "scopes": []string{"write"}, "org_id": acme})
	expectStatus(t, e, http.MethodPatch, path, writeTok, setVis("private"), http.StatusOK)
	expectStatus(t, e, http.MethodPatch, path, owner.Token, setVis("private"), http.StatusOK)
	expectStatus(t, e, http.MethodGet, path, "", nil, http.StatusNotFound)
	expectStatus(t, e, http.MethodPatch, path, stranger.Token, setVis("public"), http.StatusNotFound)
	expectStatus(t, e, http.MethodPatch, path, member.Token, setVis("public"), http.StatusForbidden)

	expectStatus(t, e, http.MethodPatch, path, admin.Token, setVis("public"), http.StatusOK)
	expectStatus(t, e, http.MethodGet, path, "", nil, http.StatusOK)
}
