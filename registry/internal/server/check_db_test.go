package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

const serviceExtra = "\n[service]\nconsumes = []\n"

type checkedVersion struct {
	Version       string            `json:"version"`
	CheckStatus   string            `json:"check_status"`
	CheckPrevious string            `json:"check_previous"`
	Signatures    map[string]string `json:"signatures"`
}

// publishChecked uploads orders (or a library when extra is empty) at version
// with a "check" form field and returns the response.
func publishChecked(t *testing.T, e *servertest.Env, s servertest.Session, name, version, extra, check string) servertest.Response {
	t.Helper()
	data := servertest.TarballWithManifest(t, "acme", name, version, "model A { id: string }\n"+version+"\n", extra)
	fields := map[string]string{}
	if check != "" {
		fields["check"] = check
	}
	r, err := e.PostPackageWithFields(s.Token, "acme", name, version, data, fields)
	if err != nil {
		t.Fatalf("publish %s@%s: %v", name, version, err)
	}
	return r
}

func checkedVersions(t *testing.T, e *servertest.Env, token, name string) map[string]checkedVersion {
	t.Helper()
	r, err := e.Do(http.MethodGet, "/api/v1/packages/acme/"+name+"/versions", token, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("list versions: status %d, err %v", r.Status, err)
	}
	var vs []checkedVersion
	r.JSON(t, &vs)
	out := map[string]checkedVersion{}
	for _, v := range vs {
		out[v.Version] = v
	}
	return out
}

func checkStatusOf(t *testing.T, r servertest.Response) (string, []string) {
	t.Helper()
	var body struct {
		CheckStatus string   `json:"check_status"`
		Warnings    []string `json:"warnings"`
	}
	r.JSON(t, &body)
	return body.CheckStatus, body.Warnings
}

func TestServiceCheckIsStoredWithItsSignatures(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	if r := publishChecked(t, e, owner, "orders", "1.0.0", serviceExtra, ""); r.Status != http.StatusCreated {
		t.Fatalf("1.0.0 without a check: status %d", r.Status)
	}
	r := publishChecked(t, e, owner, "orders", "1.1.0", serviceExtra,
		`{"breaking": false, "signatures": {"Users.get": "sig-a"}}`)
	if r.Status != http.StatusCreated {
		t.Fatalf("1.1.0 with a check: status %d, body %s", r.Status, r.Body)
	}
	if status, warnings := checkStatusOf(t, r); status != "passed" || len(warnings) != 0 {
		t.Fatalf("1.1.0 check = %q with warnings %v, want passed", status, warnings)
	}
	vs := checkedVersions(t, e, owner.Token, "orders")
	if vs["1.0.0"].CheckStatus != "not_checked" {
		t.Fatalf("1.0.0 check_status = %q, want not_checked", vs["1.0.0"].CheckStatus)
	}
	if vs["1.1.0"].Signatures["Users.get"] != "sig-a" || vs["1.1.0"].CheckPrevious != "1.0.0" {
		t.Fatalf("1.1.0 = %+v, want its signature stored and 1.0.0 as the previous version", vs["1.1.0"])
	}
}

func TestBreakingChangeWithoutMajorBumpWarnsByDefault(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	publishChecked(t, e, owner, "orders", "1.0.0", serviceExtra, "")
	r := publishChecked(t, e, owner, "orders", "1.1.0", serviceExtra, `{"breaking": true}`)
	status, warnings := checkStatusOf(t, r)
	if r.Status != http.StatusCreated || status != "bump_required" || len(warnings) != 1 {
		t.Fatalf("breaking 1.1.0: status %d, check %q, warnings %v; want 201 with a bump_required warning",
			r.Status, status, warnings)
	}
	if r := publishChecked(t, e, owner, "orders", "2.0.0", serviceExtra, `{"breaking": true}`); r.Status != http.StatusCreated {
		t.Fatalf("breaking 2.0.0: status %d", r.Status)
	} else if status, warnings := checkStatusOf(t, r); status != "breaking" || len(warnings) != 0 {
		t.Fatalf("breaking 2.0.0 check = %q with warnings %v, want breaking and no warning", status, warnings)
	}
}

func TestEnforcedBumpRefusesBreakingChange(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) { c.EnforceVersionCheck = true })
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	publishChecked(t, e, owner, "orders", "1.0.0", serviceExtra, "")
	if r := publishChecked(t, e, owner, "orders", "1.1.0", serviceExtra, `{"breaking": true}`); r.Status != http.StatusUnprocessableEntity {
		t.Fatalf("enforced breaking 1.1.0: status %d, want 422", r.Status)
	}
	if _, ok := checkedVersions(t, e, owner.Token, "orders")["1.1.0"]; ok {
		t.Fatal("a refused publish must not store the version")
	}
	if r := publishChecked(t, e, owner, "orders", "2.0.0", serviceExtra, `{"breaking": true}`); r.Status != http.StatusCreated {
		t.Fatalf("enforced breaking 2.0.0: status %d, want 201", r.Status)
	}
}

func TestLibrariesAreNotChecked(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) { c.EnforceVersionCheck = true })
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	publishChecked(t, e, owner, "orders", "1.0.0", "", "")
	r := publishChecked(t, e, owner, "orders", "1.1.0", "", `{"breaking": true, "signatures": {"x": "y"}}`)
	if r.Status != http.StatusCreated {
		t.Fatalf("library with a breaking check: status %d, want 201 (only services are checked)", r.Status)
	}
	if status, _ := checkStatusOf(t, r); status != "not_checked" {
		t.Fatalf("library check = %q, want not_checked", status)
	}
}

func TestMalformedCheckIsRejected(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	for _, check := range []string{`{"breaking":`, `{"breaking": true, "signatures": {"": "x"}}`} {
		if r := publishChecked(t, e, owner, "orders", "1.0.0", serviceExtra, check); r.Status != http.StatusBadRequest {
			t.Fatalf("check %s: status %d, want 400", check, r.Status)
		}
	}
}
