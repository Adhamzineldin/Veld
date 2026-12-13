package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

type dependentEntry struct {
	Package string `json:"package"`
	Version string `json:"version"`
	Range   string `json:"range"`
	Yanked  bool   `json:"yanked"`
}

const dependsOnLib = "\n[dependencies]\n\"@acme/lib\" = \"^1.0\"\n"

func dependentsOf(t *testing.T, e *servertest.Env, token string) []dependentEntry {
	t.Helper()
	r, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/dependents", token, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("dependents: status %d, err %v, body %s", r.Status, err, r.Body)
	}
	var out []dependentEntry
	r.JSON(t, &out)
	return out
}

func TestDependentsListsLiveDependentVersions(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	app := servertest.TarballWithManifest(t, "acme", "app", "1.0.0", "model A { id: string }\n", dependsOnLib)
	if r, err := e.Publish(owner, "acme", "app", "1.0.0", app); err != nil || r.Status != http.StatusCreated {
		t.Fatalf("publish app: status %d, err %v", r.Status, err)
	}
	got := dependentsOf(t, e, "")
	if len(got) != 1 || got[0].Package != "@acme/app" || got[0].Version != "1.0.0" || got[0].Range != "^1.0" || got[0].Yanked {
		t.Fatalf("dependents = %+v, want @acme/app 1.0.0 with range ^1.0", got)
	}
}

func TestDependentsFollowYankAndDelete(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	app := servertest.TarballWithManifest(t, "acme", "app", "1.0.0", "model A { id: string }\n", dependsOnLib)
	e.Publish(owner, "acme", "app", "1.0.0", app)
	e.Do(http.MethodPost, "/api/v1/packages/acme/app/1.0.0/yank", owner.Token, map[string]string{"reason": "bad"})
	if got := dependentsOf(t, e, ""); len(got) != 1 || !got[0].Yanked {
		t.Fatalf("yanked dependent = %+v, want it listed as yanked", got)
	}
	if r, _ := e.Do(http.MethodDelete, "/api/v1/packages/acme/app/1.0.0", owner.Token, nil); r.Status != http.StatusNoContent {
		t.Fatalf("delete app: status %d", r.Status)
	}
	if got := dependentsOf(t, e, ""); len(got) != 0 {
		t.Fatalf("after delete dependents = %+v, want none", got)
	}
}

func TestDependentsHidePrivatePackagesFromOutsiders(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	app := servertest.TarballWithManifest(t, "acme", "secret-app", "1.0.0", "model A { id: string }\n", dependsOnLib)
	e.Publish(owner, "acme", "secret-app", "1.0.0", app)
	e.SetVisibility("acme", "secret-app", "private")
	if got := dependentsOf(t, e, ""); len(got) != 0 {
		t.Fatalf("anonymous viewer saw %+v, want no private dependent", got)
	}
	if got := dependentsOf(t, e, owner.Token); len(got) != 1 {
		t.Fatalf("member viewer saw %+v, want the private dependent", got)
	}
}

func TestDependentsOfAMissingPackageAre404(t *testing.T) {
	e := servertest.New(t)
	if r, _ := e.Do(http.MethodGet, "/api/v1/packages/acme/nothing/dependents", "", nil); r.Status != http.StatusNotFound {
		t.Fatalf("dependents of a missing package: status %d, want 404", r.Status)
	}
}
