package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// suggestionOf returns the publish response's suggestion command, or "".
func suggestionOf(t *testing.T, r servertest.Response) string {
	t.Helper()
	var body struct {
		Suggestion *struct {
			Command string `json:"command"`
		} `json:"suggestion"`
	}
	r.JSON(t, &body)
	if body.Suggestion == nil {
		return ""
	}
	return body.Suggestion.Command
}

func TestNewMajorSuggestsOneDeprecationCommand(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	first := publishVersion(t, e, owner, "orders", "1.0.0", "")
	if got := suggestionOf(t, first); got != "" {
		t.Fatalf("first publish suggested %q, want nothing", got)
	}
	r := publishVersion(t, e, owner, "orders", "2.0.0", "")
	if r.Status != http.StatusCreated {
		t.Fatalf("2.0.0: status %d", r.Status)
	}
	cmd := suggestionOf(t, r)
	for _, want := range []string{`"range":"<2.0.0"`, "/api/v1/packages/acme/orders/deprecate", "superseded by 2.0.0"} {
		if !strings.Contains(cmd, want) {
			t.Fatalf("suggestion %q lacks %q", cmd, want)
		}
	}
	if r := publishVersion(t, e, owner, "orders", "1.5.0", ""); r.Status != http.StatusCreated || suggestionOf(t, r) != "" {
		t.Fatalf("1.5.0 after 2.0.0: status %d, want no suggestion", r.Status)
	}
}

// A pre-release is neither a trigger nor an existing major: 2.0.0-rc.1 suggests
// nothing, and the final 2.0.0 that follows still does.
func TestPreReleaseDoesNotCountAsAMajor(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	publishVersion(t, e, owner, "orders", "1.0.0", "")
	if r := publishVersion(t, e, owner, "orders", "2.0.0-rc.1", ""); r.Status != http.StatusCreated || suggestionOf(t, r) != "" {
		t.Fatalf("2.0.0-rc.1: status %d, want no suggestion", r.Status)
	}
	r := publishVersion(t, e, owner, "orders", "2.0.0", "")
	if cmd := suggestionOf(t, r); !strings.Contains(cmd, `"range":"<2.0.0"`) {
		t.Fatalf("2.0.0 after its rc: suggestion %q, want the <2.0.0 deprecation", cmd)
	}
}
