package server_test

import (
	"net/http"
	"testing"
)

// A range deprecation is audited once per version it changed, like the
// single-version one, with the range and the sunset in the detail. A range
// that matches nothing and a refused request record nothing. Clearing a
// deprecation (an empty message on one version) is audited too.
func TestRangeDeprecateAndClearingAreAudited(t *testing.T) {
	f := newDeprecateFixture(t)
	base := len(orgAudit(t, f.e, "acme"))

	if status, _ := f.deprecate(t, f.owner.Token, map[string]string{"range": ">=9.0.0", "message": "none match"}); status != http.StatusOK {
		t.Fatalf("empty range: status %d", status)
	}
	if status, _ := f.deprecate(t, f.owner.Token, map[string]string{"range": "<2.0.0", "message": ""}); status != http.StatusBadRequest {
		t.Fatalf("empty message: status %d", status)
	}
	if rows := orgAudit(t, f.e, "acme"); len(rows) != base {
		t.Fatalf("no-op requests recorded %d rows: %+v", len(rows)-base, rows[base:])
	}

	status, _ := f.deprecate(t, f.owner.Token, map[string]string{"range": "<2.0.0", "message": "use 2.x", "sunset": "2027-06-01T00:00:00Z"})
	if status != http.StatusOK {
		t.Fatalf("range deprecate: status %d", status)
	}
	rows := orgAudit(t, f.e, "acme")
	if len(rows) != base+2 {
		t.Fatalf("%d rows, want %d: %+v", len(rows), base+2, rows[base:])
	}
	for i, v := range []string{"1.0.0", "1.1.0"} {
		row := rows[base+i]
		wantRow(t, row, "version.deprecate", "owner", "@acme/lib@"+v)
		if row.Detail["message"] != "use 2.x" || row.Detail["range"] != "<2.0.0" || row.Detail["sunset"] != "2027-06-01T00:00:00Z" {
			t.Fatalf("detail of %s = %v", v, row.Detail)
		}
	}

	expectStatus(t, f.e, http.MethodPost, "/api/v1/packages/acme/lib/1.0.0/deprecate", f.owner.Token, map[string]string{"message": ""}, http.StatusOK)
	rows = orgAudit(t, f.e, "acme")
	if len(rows) != base+3 {
		t.Fatalf("%d rows after clearing, want %d", len(rows), base+3)
	}
	wantRow(t, rows[base+2], "version.deprecate", "owner", "@acme/lib@1.0.0")
	if rows[base+2].Detail["message"] != "" {
		t.Fatalf("clearing detail = %v", rows[base+2].Detail)
	}
}
