package server_test

import (
	"net/http"
	"reflect"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

type serviceVersion struct {
	Version  string   `json:"version"`
	Kind     string   `json:"kind"`
	Consumes []string `json:"consumes"`
}

func serviceVersions(t *testing.T, e *servertest.Env, token string) map[string]serviceVersion {
	t.Helper()
	r, err := e.Do(http.MethodGet, "/api/v1/packages/acme/orders/versions", token, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("list versions: status %d, err %v", r.Status, err)
	}
	var vs []serviceVersion
	r.JSON(t, &vs)
	out := map[string]serviceVersion{}
	for _, v := range vs {
		out[v.Version] = v
	}
	return out
}

// A [service] table makes the package a service and records what it consumes.
func TestServiceMetadataIsStoredFromTheManifest(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	extra := "\n[service]\nconsumes = [\"@acme/users\", \"@acme/billing\"]\n"
	data := servertest.TarballWithManifest(t, "acme", "orders", "1.0.0", "model A { id: string }\n", extra)
	if r, err := e.Publish(owner, "acme", "orders", "1.0.0", data); err != nil || r.Status != http.StatusCreated {
		t.Fatalf("publish service: status %d, err %v, body %s", r.Status, err, r.Body)
	}
	e.PublishOK(owner, "acme", "orders", "1.1.0") // no [service]: kind unknown
	vs := serviceVersions(t, e, owner.Token)
	if vs["1.0.0"].Kind != "service" || !reflect.DeepEqual(vs["1.0.0"].Consumes, []string{"@acme/users", "@acme/billing"}) {
		t.Fatalf("1.0.0 = %+v, want kind service with its consumes", vs["1.0.0"])
	}
	if vs["1.1.0"].Kind != "unknown" || len(vs["1.1.0"].Consumes) != 0 {
		t.Fatalf("1.1.0 = %+v, want kind unknown and no consumes", vs["1.1.0"])
	}
}

func TestServiceConsumesMustBeValidOtherPackages(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	for _, consumes := range []string{
		`["users"]`,                      // not @org/name
		`["@acme/orders"]`,               // itself
		`["@acme/users", "@acme/users"]`, // listed twice
	} {
		extra := "\n[service]\nconsumes = " + consumes + "\n"
		data := servertest.TarballWithManifest(t, "acme", "orders", "1.0.0", "model A { id: string }\n", extra)
		r, err := e.Publish(owner, "acme", "orders", "1.0.0", data)
		if err != nil || r.Status != http.StatusUnprocessableEntity {
			t.Fatalf("consumes %s: status %d, err %v, want 422", consumes, r.Status, err)
		}
	}
}
