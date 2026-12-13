package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

type yankedVersion struct {
	Version    string `json:"version"`
	Yanked     bool   `json:"yanked"`
	YankReason string `json:"yank_reason"`
	Deprecated string `json:"deprecated"`
}

// yankFixture publishes acme/lib 1.0.0 and 1.1.0 and returns the owner.
func yankFixture(t *testing.T) (*servertest.Env, servertest.Session) {
	t.Helper()
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	e.PublishOK(owner, "acme", "lib", "1.1.0")
	return e, owner
}

func versionsOf(t *testing.T, e *servertest.Env, token string) map[string]yankedVersion {
	t.Helper()
	r, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/versions", token, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("list versions: status %d, err %v", r.Status, err)
	}
	var vs []yankedVersion
	r.JSON(t, &vs)
	out := map[string]yankedVersion{}
	for _, v := range vs {
		out[v.Version] = v
	}
	return out
}

func TestYankHidesVersionFromListingsButKeepsDownloads(t *testing.T) {
	e, owner := yankFixture(t)
	r, err := e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/yank", owner.Token, map[string]string{"reason": "broken codegen"})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("yank: status %d, err %v, body %s", r.Status, err, r.Body)
	}
	v := versionsOf(t, e, owner.Token)["1.1.0"]
	if !v.Yanked || v.YankReason != "broken codegen" || v.Deprecated != "yanked: broken codegen" {
		t.Fatalf("yanked version listing = %+v", v)
	}
	if versionsOf(t, e, owner.Token)["1.0.0"].Yanked {
		t.Fatal("yanking 1.1.0 must not yank 1.0.0")
	}
	var pkg struct {
		Package struct {
			LatestVersion string `json:"latest_version"`
		} `json:"package"`
	}
	r, err = e.Do(http.MethodGet, "/api/v1/packages/acme/lib", "", nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("get package: status %d, err %v", r.Status, err)
	}
	r.JSON(t, &pkg)
	if pkg.Package.LatestVersion != "1.0.0" {
		t.Fatalf("latest_version = %q, want the unyanked 1.0.0", pkg.Package.LatestVersion)
	}
	r, err = e.Do(http.MethodGet, "/api/v1/packages/acme/lib/1.1.0/download", "", nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("download of a yanked version: status %d, err %v; lockfiles need it", r.Status, err)
	}
}

func TestYankNeedsAReasonAndIsNotRepeated(t *testing.T) {
	e, owner := yankFixture(t)
	r, _ := e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/yank", owner.Token, map[string]string{"reason": "  "})
	if r.Status != http.StatusBadRequest {
		t.Fatalf("yank without a reason: status %d, want 400", r.Status)
	}
	if r, _ = e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/yank", owner.Token, map[string]string{"reason": "bad"}); r.Status != http.StatusOK {
		t.Fatalf("first yank: status %d", r.Status)
	}
	if r, _ = e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/yank", owner.Token, map[string]string{"reason": "again"}); r.Status != http.StatusConflict {
		t.Fatalf("second yank: status %d, want 409", r.Status)
	}
}

func TestUnyankRestoresTheVersion(t *testing.T) {
	e, owner := yankFixture(t)
	e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/yank", owner.Token, map[string]string{"reason": "bad"})
	if r, _ := e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/unyank", owner.Token, nil); r.Status != http.StatusOK {
		t.Fatalf("unyank: status %d", r.Status)
	}
	v := versionsOf(t, e, owner.Token)["1.1.0"]
	if v.Yanked || v.Deprecated != "" || v.YankReason != "" {
		t.Fatalf("after unyank = %+v, want a plain version", v)
	}
	if r, _ := e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/unyank", owner.Token, nil); r.Status != http.StatusConflict {
		t.Fatalf("unyank of a live version: status %d, want 409", r.Status)
	}
}

func TestYankKeepsAnExistingDeprecationMessage(t *testing.T) {
	e, owner := yankFixture(t)
	if r, _ := e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/deprecate", owner.Token, map[string]string{"message": "use 2.x"}); r.Status != http.StatusOK {
		t.Fatalf("deprecate: status %d", r.Status)
	}
	e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/yank", owner.Token, map[string]string{"reason": "bad"})
	if v := versionsOf(t, e, owner.Token)["1.1.0"]; v.Deprecated != "use 2.x" || !v.Yanked {
		t.Fatalf("yanked deprecated version = %+v, want its own message kept", v)
	}
}

func TestYankNeedsAdminRoleAndAnExistingVersion(t *testing.T) {
	e, owner := yankFixture(t)
	bob := e.Register("bob@example.com", "bob", "correct horse battery")
	e.AddMember(owner, "acme", "bob", "member")
	if r, _ := e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.1.0/yank", bob.Token, map[string]string{"reason": "bad"}); r.Status != http.StatusForbidden {
		t.Fatalf("member yank: status %d, want 403", r.Status)
	}
	if r, _ := e.Do(http.MethodPost, "/api/v1/packages/acme/lib/9.9.9/yank", owner.Token, map[string]string{"reason": "bad"}); r.Status != http.StatusNotFound {
		t.Fatalf("yank of a missing version: status %d, want 404", r.Status)
	}
}
