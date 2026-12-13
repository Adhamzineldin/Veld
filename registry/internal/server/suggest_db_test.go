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
	first := publishChecked(t, e, owner, "orders", "1.0.0", "", "")
	if got := suggestionOf(t, first); got != "" {
		t.Fatalf("first publish suggested %q, want nothing", got)
	}
	r := publishChecked(t, e, owner, "orders", "2.0.0", "", "")
	if r.Status != http.StatusCreated {
		t.Fatalf("2.0.0: status %d", r.Status)
	}
	cmd := suggestionOf(t, r)
	for _, want := range []string{`"range":"<2.0.0"`, "/api/v1/packages/acme/orders/deprecate", "superseded by 2.0.0"} {
		if !strings.Contains(cmd, want) {
			t.Fatalf("suggestion %q lacks %q", cmd, want)
		}
	}
	if r := publishChecked(t, e, owner, "orders", "1.5.0", "", ""); r.Status != http.StatusCreated || suggestionOf(t, r) != "" {
		t.Fatalf("1.5.0 after 2.0.0: status %d, want no suggestion", r.Status)
	}
}
