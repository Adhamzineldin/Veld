package server_test

import (
	"net/http"
	"strings"
	"testing"
)

const oneVersionDeprecate = "/api/v1/packages/acme/lib/1.0.0/deprecate"

// An empty or blank message on one version clears its deprecation, says so,
// and is audited; the range route refuses an empty message instead.
func TestBlankMessageClearsASingleVersionDeprecation(t *testing.T) {
	f := newDeprecateFixture(t)
	expectStatus(t, f.e, http.MethodPost, oneVersionDeprecate, f.owner.Token, map[string]string{"message": "old"}, http.StatusOK)
	base := len(orgAudit(t, f.e, "acme"))

	r, err := f.e.Do(http.MethodPost, oneVersionDeprecate, f.owner.Token, map[string]string{"message": "   "})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("blank message: status %d, err %v", r.Status, err)
	}
	var out map[string]string
	r.JSON(t, &out)
	if !strings.Contains(out["message"], "cleared") {
		t.Fatalf("response %v does not say the deprecation was cleared", out)
	}
	if got := listed(t, f)["1.0.0"].Deprecated; got != "" {
		t.Fatalf("deprecated = %q after clearing, want empty", got)
	}
	if rows := orgAudit(t, f.e, "acme"); len(rows) != base+1 {
		t.Fatalf("%d audit rows after clearing, want %d", len(rows), base+1)
	}
}

// Clearing a version that has no deprecation is answered as such, not as a
// success that did something, and writes no audit row.
func TestClearingAnUndeprecatedVersionSaysSoAndRecordsNothing(t *testing.T) {
	f := newDeprecateFixture(t)
	base := len(orgAudit(t, f.e, "acme"))
	r, err := f.e.Do(http.MethodPost, oneVersionDeprecate, f.owner.Token, map[string]string{"message": ""})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("status %d, err %v", r.Status, err)
	}
	var out map[string]string
	r.JSON(t, &out)
	if !strings.Contains(out["message"], "not deprecated") {
		t.Fatalf("response %v does not say there was nothing to clear", out)
	}
	if rows := orgAudit(t, f.e, "acme"); len(rows) != base {
		t.Fatalf("a no-op clear recorded %d audit rows", len(rows)-base)
	}
}

// A single-version message has the same 500-character limit as the range
// route, and is stored trimmed.
func TestSingleVersionDeprecationMessageIsBoundedAndTrimmed(t *testing.T) {
	f := newDeprecateFixture(t)
	expectStatus(t, f.e, http.MethodPost, oneVersionDeprecate, f.owner.Token,
		map[string]string{"message": strings.Repeat("x", 501)}, http.StatusBadRequest)
	expectStatus(t, f.e, http.MethodPost, oneVersionDeprecate, f.owner.Token, map[string]string{"message": "  use 2.x  "}, http.StatusOK)
	if got := listed(t, f)["1.0.0"].Deprecated; got != "use 2.x" {
		t.Fatalf("deprecated = %q, want %q", got, "use 2.x")
	}
}
