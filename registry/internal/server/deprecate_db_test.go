package server_test

import (
	"net/http"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

type deprecateFixture struct {
	e     *servertest.Env
	owner servertest.Session
}

// newDeprecateFixture publishes acme/lib at 1.0.0, 1.1.0, 2.0.0 and 2.1.0-rc.1.
func newDeprecateFixture(t *testing.T) deprecateFixture {
	t.Helper()
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	for _, v := range []string{"1.0.0", "1.1.0", "2.0.0", "2.1.0-rc.1"} {
		e.PublishOK(owner, "acme", "lib", v)
	}
	return deprecateFixture{e: e, owner: owner}
}

func (f deprecateFixture) deprecate(t *testing.T, token string, body map[string]string) (int, []string) {
	t.Helper()
	r, err := f.e.Do(http.MethodPost, "/api/v1/packages/acme/lib/deprecate", token, body)
	if err != nil {
		t.Fatalf("deprecate: %v", err)
	}
	var out struct {
		Versions []string `json:"versions"`
	}
	if r.Status == http.StatusOK {
		r.JSON(t, &out)
	}
	return r.Status, out.Versions
}

func listed(t *testing.T, f deprecateFixture) map[string]yankedVersion {
	t.Helper()
	return versionsOf(t, f.e, f.owner.Token)
}

func TestBulkDeprecateHitsOnlyTheRange(t *testing.T) {
	f := newDeprecateFixture(t)
	status, matched := f.deprecate(t, f.owner.Token, map[string]string{"range": "<2.0.0", "message": "use 2.x"})
	if status != http.StatusOK {
		t.Fatalf("bulk deprecate: status %d", status)
	}
	if len(matched) != 2 || matched[0] != "1.0.0" || matched[1] != "1.1.0" {
		t.Fatalf("matched = %v, want [1.0.0 1.1.0]", matched)
	}
	got := listed(t, f)
	if got["1.0.0"].Deprecated != "use 2.x" || got["1.1.0"].Deprecated != "use 2.x" {
		t.Fatalf("1.x listing = %+v, want deprecated", got)
	}
	if got["2.0.0"].Deprecated != "" {
		t.Fatalf("2.0.0 = %+v, want untouched", got["2.0.0"])
	}
}

func TestBulkDeprecateRejectsBadInput(t *testing.T) {
	f := newDeprecateFixture(t)
	cases := []map[string]string{
		{"range": "latest", "message": "x"},
		{"range": "", "message": "x"},
		{"range": "<2.0.0", "message": "  "},
		{"range": "<2.0.0", "message": "x", "sunset": "next year"},
	}
	for _, body := range cases {
		if status, _ := f.deprecate(t, f.owner.Token, body); status != http.StatusBadRequest {
			t.Fatalf("body %v: status %d, want 400", body, status)
		}
	}
}

func TestBulkDeprecateNeedsAdminRole(t *testing.T) {
	f := newDeprecateFixture(t)
	bob := f.e.Register("bob@example.com", "bob", "correct horse battery")
	f.e.AddMember(f.owner, "acme", "bob", "member")
	if status, _ := f.deprecate(t, bob.Token, map[string]string{"range": "*", "message": "x"}); status != http.StatusForbidden {
		t.Fatalf("member bulk deprecate: status %d, want 403", status)
	}
}

func TestPerVersionDeprecateStillWorks(t *testing.T) {
	f := newDeprecateFixture(t)
	r, err := f.e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.0.0/deprecate", f.owner.Token, map[string]string{"message": "old"})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("per-version deprecate: status %d, err %v", r.Status, err)
	}
	if got := listed(t, f)["1.0.0"].Deprecated; got != "old" {
		t.Fatalf("1.0.0 deprecated = %q, want old", got)
	}
}

func TestDownloadOfDeprecatedVersionCarriesLifecycleHeaders(t *testing.T) {
	f := newDeprecateFixture(t)
	sunset := time.Now().UTC().Add(72 * time.Hour).Truncate(time.Second)
	if status, _ := f.deprecate(t, f.owner.Token, map[string]string{
		"range": "<2.0.0", "message": "use 2.x", "sunset": sunset.Format(time.RFC3339),
	}); status != http.StatusOK {
		t.Fatalf("bulk deprecate: status %d", status)
	}
	r, err := f.e.Do(http.MethodGet, "/api/v1/packages/acme/lib/1.0.0/download", "", nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("download: status %d, err %v", r.Status, err)
	}
	if r.Header.Get("Deprecation") != "true" {
		t.Errorf("Deprecation = %q, want true", r.Header.Get("Deprecation"))
	}
	if want := sunset.UTC().Format(http.TimeFormat); r.Header.Get("Sunset") != want {
		t.Errorf("Sunset = %q, want %q", r.Header.Get("Sunset"), want)
	}
	if r.Header.Get("X-Veld-Latest") != "2.0.0" {
		t.Errorf("X-Veld-Latest = %q, want 2.0.0 (the pre-release is never latest)", r.Header.Get("X-Veld-Latest"))
	}
	if want := `</api/v1/packages/acme/lib/2.0.0/download>; rel="successor-version"`; r.Header.Get("Link") != want {
		t.Errorf("Link = %q, want %q", r.Header.Get("Link"), want)
	}
}

func TestCurrentVersionDownloadHasNoDeprecationHeaders(t *testing.T) {
	f := newDeprecateFixture(t)
	f.deprecate(t, f.owner.Token, map[string]string{"range": "<2.0.0", "message": "use 2.x"})
	r, err := f.e.Do(http.MethodGet, "/api/v1/packages/acme/lib/2.0.0/download", "", nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("download: status %d, err %v", r.Status, err)
	}
	for _, h := range []string{"Deprecation", "Sunset", "Link"} {
		if r.Header.Get(h) != "" {
			t.Errorf("%s = %q on a current version, want none", h, r.Header.Get(h))
		}
	}
	if r.Header.Get("X-Veld-Latest") != "2.0.0" {
		t.Errorf("X-Veld-Latest = %q, want 2.0.0", r.Header.Get("X-Veld-Latest"))
	}
}

func TestSunsetPassedIsReportedNotEnforced(t *testing.T) {
	f := newDeprecateFixture(t)
	past := time.Now().UTC().Add(-time.Hour).Format(time.RFC3339)
	f.deprecate(t, f.owner.Token, map[string]string{"range": "<2.0.0", "message": "gone soon", "sunset": past})
	r, err := f.e.Do(http.MethodGet, "/api/v1/packages/acme/lib/versions", "", nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("list: status %d, err %v", r.Status, err)
	}
	var vs []struct {
		Version      string `json:"version"`
		SunsetPassed bool   `json:"sunset_passed"`
	}
	r.JSON(t, &vs)
	for _, v := range vs {
		if v.Version == "1.0.0" && !v.SunsetPassed {
			t.Fatal("1.0.0 is past its sunset but sunset_passed is false")
		}
		if v.Version == "2.0.0" && v.SunsetPassed {
			t.Fatal("2.0.0 has no sunset but sunset_passed is true")
		}
	}
	if r, err := f.e.Do(http.MethodGet, "/api/v1/packages/acme/lib/1.0.0/download", "", nil); err != nil || r.Status != http.StatusOK {
		t.Fatalf("a passed sunset must never block a download: status %d, err %v", r.Status, err)
	}
}

// Clearing a deprecation with the per-version route also clears its sunset, so
// a live version never reports a passed sunset.
func TestClearingDeprecationDropsTheSunset(t *testing.T) {
	f := newDeprecateFixture(t)
	past := time.Now().UTC().Add(-time.Hour).Format(time.RFC3339)
	f.deprecate(t, f.owner.Token, map[string]string{"range": "<2.0.0", "message": "gone", "sunset": past})
	r, err := f.e.Do(http.MethodPost, "/api/v1/packages/acme/lib/1.0.0/deprecate", f.owner.Token, map[string]string{"message": ""})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("clear deprecation: status %d, err %v", r.Status, err)
	}
	var vs []struct {
		Version      string     `json:"version"`
		SunsetAt     *time.Time `json:"sunset_at"`
		SunsetPassed bool       `json:"sunset_passed"`
	}
	lr, err := f.e.Do(http.MethodGet, "/api/v1/packages/acme/lib/versions", "", nil)
	if err != nil || lr.Status != http.StatusOK {
		t.Fatalf("list: status %d, err %v", lr.Status, err)
	}
	lr.JSON(t, &vs)
	for _, v := range vs {
		if v.Version == "1.0.0" && (v.SunsetPassed || v.SunsetAt != nil) {
			t.Fatalf("live 1.0.0 kept its sunset: %+v", v)
		}
	}
}
