package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

type deploymentEntry struct {
	Environment string `json:"environment"`
	Version     string `json:"version"`
}

func recordDeployment(t *testing.T, e *servertest.Env, token, env, version string) int {
	t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/packages/acme/lib/deployments", token,
		map[string]string{"environment": env, "version": version})
	if err != nil {
		t.Fatalf("record deployment: %v", err)
	}
	return r.Status
}

func deploymentsOf(t *testing.T, e *servertest.Env, token string) []deploymentEntry {
	t.Helper()
	r, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/deployments", token, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("list deployments: status %d, err %v", r.Status, err)
	}
	var out []deploymentEntry
	r.JSON(t, &out)
	return out
}

func TestDeploymentsRecordTheVersionPerEnvironment(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	e.PublishOK(owner, "acme", "lib", "1.1.0")
	if s := recordDeployment(t, e, owner.Token, "prod", "1.0.0"); s != http.StatusOK {
		t.Fatalf("record prod 1.0.0: status %d", s)
	}
	if s := recordDeployment(t, e, owner.Token, "staging", "1.1.0"); s != http.StatusOK {
		t.Fatalf("record staging 1.1.0: status %d", s)
	}
	if s := recordDeployment(t, e, owner.Token, "prod", "1.1.0"); s != http.StatusOK {
		t.Fatalf("record prod 1.1.0 again: status %d", s)
	}
	got := deploymentsOf(t, e, "")
	want := []deploymentEntry{{"prod", "1.1.0"}, {"staging", "1.1.0"}}
	if len(got) != len(want) || got[0] != want[0] || got[1] != want[1] {
		t.Fatalf("deployments = %+v, want %+v (one row per environment)", got, want)
	}
}

func TestDeploymentsRejectBadInput(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	if s := recordDeployment(t, e, owner.Token, "Prod!", "1.0.0"); s != http.StatusBadRequest {
		t.Fatalf("bad environment name: status %d, want 400", s)
	}
	if s := recordDeployment(t, e, owner.Token, "prod", "9.9.9"); s != http.StatusNotFound {
		t.Fatalf("unknown version: status %d, want 404", s)
	}
	e.Do(http.MethodDelete, "/api/v1/packages/acme/lib/1.0.0", owner.Token, nil)
	if s := recordDeployment(t, e, owner.Token, "prod", "1.0.0"); s != http.StatusNotFound {
		t.Fatalf("deleted version: status %d, want 404", s)
	}
}

func TestDeploymentsNeedAdminRoleAndVisibility(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	bob := e.Register("bob@example.com", "bob", "correct horse battery")
	e.AddMember(owner, "acme", "bob", "member")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	if s := recordDeployment(t, e, bob.Token, "prod", "1.0.0"); s != http.StatusForbidden {
		t.Fatalf("member records: status %d, want 403", s)
	}
	recordDeployment(t, e, owner.Token, "prod", "1.0.0")
	e.SetVisibility("acme", "lib", "private")
	if r, _ := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/deployments", "", nil); r.Status != http.StatusNotFound {
		t.Fatalf("anonymous list of a private package: status %d, want 404", r.Status)
	}
}
