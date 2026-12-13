package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// lifecycleRoute is one route added by the version-lifecycle work, or a
// neighbour of it, with a body that is valid for a caller who may use it.
type lifecycleRoute struct {
	method, path string
	body         any
	write        bool // changes state: needs a write-scope credential
}

func lifecycleRoutes() []lifecycleRoute {
	const p = "/api/v1/packages/acme/lib"
	return []lifecycleRoute{
		{http.MethodGet, p, nil, false},
		{http.MethodGet, p + "/versions", nil, false},
		{http.MethodGet, p + "/dependents", nil, false},
		{http.MethodGet, p + "/deployments", nil, false},
		{http.MethodGet, p + "/1.0.0/download", nil, false},
		{http.MethodPost, p + "/1.0.0/yank", map[string]string{"reason": "bad"}, true},
		{http.MethodDelete, p + "/1.0.0/yank", nil, true},
		{http.MethodPost, p + "/deprecate", map[string]string{"range": "<2.0.0", "message": "old"}, true},
		{http.MethodPost, p + "/1.0.0/deprecate", map[string]string{"message": "old"}, true},
		{http.MethodPost, p + "/deployments", map[string]string{"environment": "prod", "version": "1.0.0"}, true},
	}
}

type accessFixture struct {
	e                       *servertest.Env
	owner, member, stranger servertest.Session
	readOnly, otherOrgToken string
	otherOrgID              string
}

func newAccessFixture(t *testing.T, visibility string) accessFixture {
	t.Helper()
	e := servertest.New(t)
	f := accessFixture{e: e}
	f.owner = e.Register("owner@example.com", "owner", "correct horse battery")
	f.member = e.Register("member@example.com", "member", "correct horse battery")
	f.stranger = e.Register("stranger@example.com", "stranger", "correct horse battery")
	e.CreateOrg(f.owner, "acme")
	e.AddMember(f.owner, "acme", "member", "member")
	e.PublishOK(f.owner, "acme", "lib", "1.0.0")
	e.PublishOK(f.owner, "acme", "lib", "1.1.0")
	e.SetVisibility("acme", "lib", visibility)
	f.readOnly, _ = e.CreateAPIToken(f.owner.Token, map[string]any{"name": "ro", "scopes": []string{"read"}})
	f.otherOrgID = e.CreateOrg(f.owner, "side")
	f.otherOrgToken, _ = e.CreateAPIToken(f.owner.Token, map[string]any{
		"name": "side", "scopes": []string{"admin"}, "org_id": f.otherOrgID})
	return f
}

func (f accessFixture) status(t *testing.T, rt lifecycleRoute, token string) int {
	t.Helper()
	r, err := f.e.Do(rt.method, rt.path, token, rt.body)
	if err != nil {
		t.Fatalf("%s %s: %v", rt.method, rt.path, err)
	}
	return r.Status
}

// A private package does not exist for anyone outside its organization, on
// every lifecycle route, read or write; nothing changes behind those answers.
func TestPrivatePackageLifecycleRoutesAre404ToOutsiders(t *testing.T) {
	f := newAccessFixture(t, "private")
	outsiders := map[string]string{
		"anonymous": "", "stranger": f.stranger.Token, "token bound to another org": f.otherOrgToken,
	}
	for _, rt := range lifecycleRoutes() {
		for who, token := range outsiders {
			want := http.StatusNotFound
			if rt.write && token == "" {
				want = http.StatusUnauthorized
			}
			if got := f.status(t, rt, token); got != want {
				t.Errorf("%s %s as %s: status %d, want %d", rt.method, rt.path, who, got, want)
			}
		}
	}
	v := versionsOf(t, f.e, f.owner.Token)
	if v["1.0.0"].Yanked || v["1.0.0"].Deprecated != "" || v["1.1.0"].Deprecated != "" {
		t.Fatalf("an outsider changed the package: %+v", v)
	}
	if n := count(t, f.e, `SELECT count(*) FROM deployments`); n != 0 {
		t.Fatalf("%d deployments recorded by outsiders", n)
	}
}

// A stranger cannot tell a private package from one that does not exist: the
// write routes answer the same for both.
func TestOutsiderCannotTellAPrivatePackageFromAMissingOne(t *testing.T) {
	f := newAccessFixture(t, "private")
	for _, rt := range lifecycleRoutes() {
		if !rt.write {
			continue
		}
		missing := rt
		missing.path = strings.Replace(rt.path, "/acme/lib", "/acme/nothing", 1)
		for who, token := range map[string]string{"stranger": f.stranger.Token, "token bound to another org": f.otherOrgToken} {
			a, b := f.status(t, rt, token), f.status(t, missing, token)
			if a != http.StatusNotFound || b != http.StatusNotFound {
				t.Errorf("%s %s as %s: private %d, missing %d, want 404 for both", rt.method, rt.path, who, a, b)
			}
		}
	}
}

// Inside the organization the same rules hold as for the neighbours: a read
// token and a plain member may read but never change anything.
func TestLifecycleWritesNeedAdminRoleAndWriteScope(t *testing.T) {
	for _, visibility := range []string{"public", "private"} {
		f := newAccessFixture(t, visibility)
		for _, rt := range lifecycleRoutes() {
			if !rt.write {
				if got := f.status(t, rt, f.member.Token); got != http.StatusOK {
					t.Errorf("%s: member %s %s: status %d, want 200", visibility, rt.method, rt.path, got)
				}
				continue
			}
			if got := f.status(t, rt, f.readOnly); got != http.StatusForbidden {
				t.Errorf("%s: read token %s %s: status %d, want 403", visibility, rt.method, rt.path, got)
			}
			if got := f.status(t, rt, f.member.Token); got != http.StatusForbidden {
				t.Errorf("%s: member %s %s: status %d, want 403", visibility, rt.method, rt.path, got)
			}
			if visibility == "public" {
				if got := f.status(t, rt, f.stranger.Token); got != http.StatusForbidden {
					t.Errorf("public: stranger %s %s: status %d, want 403", rt.method, rt.path, got)
				}
			}
		}
		if v := versionsOf(t, f.e, f.owner.Token); v["1.0.0"].Yanked || v["1.0.0"].Deprecated != "" {
			t.Fatalf("%s: a refused caller changed the package: %+v", visibility, v)
		}
	}
}

// Dependents never shows a private dependent to someone outside the
// dependent's own organization, even when the dependency itself is public.
func TestDependentsNeverRevealAPrivateDependentOutsideItsOrg(t *testing.T) {
	e := servertest.New(t)
	acme := e.Register("owner@example.com", "owner", "correct horse battery")
	other := e.Register("other@example.com", "other", "correct horse battery")
	stranger := e.Register("stranger@example.com", "stranger", "correct horse battery")
	e.CreateOrg(acme, "acme")
	otherOrgID := e.CreateOrg(other, "other")
	e.PublishOK(acme, "acme", "lib", "1.0.0")
	publishDependent := func(s servertest.Session, org, name string) {
		data := servertest.TarballWithManifest(t, org, name, "1.0.0", "model A { id: string }\n", dependsOnLib)
		if r, err := e.Publish(s, org, name, "1.0.0", data); err != nil || r.Status != http.StatusCreated {
			t.Fatalf("publish %s/%s: status %d, err %v, body %s", org, name, r.Status, err, r.Body)
		}
	}
	publishDependent(acme, "acme", "own-private")
	publishDependent(other, "other", "their-public")
	publishDependent(other, "other", "their-private")
	e.SetVisibility("acme", "own-private", "private")
	e.SetVisibility("other", "their-private", "private")
	otherBound, _ := e.CreateAPIToken(other.Token, map[string]any{
		"name": "t", "scopes": []string{"admin"}, "org_id": otherOrgID})

	names := func(token string) map[string]bool {
		out := map[string]bool{}
		for _, d := range dependentsOf(t, e, token) {
			out[d.Package] = true
		}
		return out
	}
	for who, tc := range map[string]struct {
		token string
		want  []string
	}{
		"anonymous":                    {"", []string{"@other/their-public"}},
		"stranger":                     {stranger.Token, []string{"@other/their-public"}},
		"owner of the dependency":      {acme.Token, []string{"@acme/own-private", "@other/their-public"}},
		"owner of the other org":       {other.Token, []string{"@other/their-private", "@other/their-public"}},
		"token bound to the other org": {otherBound, []string{"@other/their-private", "@other/their-public"}},
	} {
		got := names(tc.token)
		if len(got) != len(tc.want) {
			t.Errorf("%s saw %v, want %v", who, got, tc.want)
			continue
		}
		for _, w := range tc.want {
			if !got[w] {
				t.Errorf("%s saw %v, want %v", who, got, tc.want)
			}
		}
	}
}

// Yank, unyank and deprecation never delete or retire a blob: the version
// stays downloadable by its exact number, byte for byte.
func TestYankAndDeprecationKeepEveryBlob(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	d1 := e.PublishOK(owner, "acme", "lib", "1.0.0")
	d2 := e.PublishOK(owner, "acme", "lib", "1.1.0")
	blobsBefore := blobFiles(t, e)
	if len(blobsBefore) != 2 {
		t.Fatalf("blobs before = %v, want 2", blobsBefore)
	}
	const p = "/api/v1/packages/acme/lib"
	expectStatus(t, e, http.MethodPost, p+"/1.0.0/yank", owner.Token, map[string]string{"reason": "bad"}, http.StatusOK)
	expectStatus(t, e, http.MethodPost, p+"/deprecate", owner.Token, map[string]string{"range": "*", "message": "old"}, http.StatusOK)
	expectStatus(t, e, http.MethodPost, p+"/deployments", owner.Token, map[string]string{"environment": "prod", "version": "1.1.0"}, http.StatusOK)
	for version, want := range map[string][]byte{"1.0.0": d1, "1.1.0": d2} {
		r, err := e.Do(http.MethodGet, p+"/"+version+"/download", "", nil)
		if err != nil || r.Status != http.StatusOK || string(r.Body) != string(want) {
			t.Fatalf("download %s while yanked or deprecated: status %d, err %v, bytes equal %v", version, r.Status, err, string(r.Body) == string(want))
		}
	}
	expectStatus(t, e, http.MethodDelete, p+"/1.0.0/yank", owner.Token, nil, http.StatusOK)
	if got := blobFiles(t, e); len(got) != 2 {
		t.Fatalf("blobs after yank, deprecate, unyank = %v, want the same 2 as before %v", got, blobsBefore)
	}
	if n := count(t, e, `SELECT count(*) FROM package_versions WHERE deleted_at IS NOT NULL`); n != 0 {
		t.Fatalf("%d versions tombstoned by yank or deprecation", n)
	}
}
