package server_test

import (
	"net/http"
	"testing"
)

// Yank and unyank are audited on the org with the version as the target and
// the yank reason in the detail. A repeated or refused request records nothing.
func TestYankAndUnyankAreAudited(t *testing.T) {
	e, owner := yankFixture(t)
	base := len(orgAudit(t, e, "acme"))
	const path = "/api/v1/packages/acme/lib/1.1.0/yank"

	expectStatus(t, e, http.MethodPost, path, owner.Token, map[string]string{"reason": ""}, http.StatusBadRequest)
	expectStatus(t, e, http.MethodDelete, path, owner.Token, nil, http.StatusConflict) // not yanked yet
	expectStatus(t, e, http.MethodPost, "/api/v1/packages/acme/lib/9.9.9/yank", owner.Token, map[string]string{"reason": "x"}, http.StatusNotFound)
	expectStatus(t, e, http.MethodPost, path, owner.Token, map[string]string{"reason": "broken codegen"}, http.StatusOK)
	expectStatus(t, e, http.MethodPost, path, owner.Token, map[string]string{"reason": "again"}, http.StatusConflict)
	expectStatus(t, e, http.MethodDelete, path, owner.Token, nil, http.StatusOK)
	expectStatus(t, e, http.MethodDelete, path, owner.Token, nil, http.StatusConflict)

	rows := orgAudit(t, e, "acme")
	if len(rows) != base+2 {
		t.Fatalf("%d rows, want %d: %+v", len(rows), base+2, rows[base:])
	}
	wantRow(t, rows[base], "version.yank", "owner", "@acme/lib@1.1.0")
	if rows[base].Detail["reason"] != "broken codegen" {
		t.Fatalf("yank detail = %v", rows[base].Detail)
	}
	wantRow(t, rows[base+1], "version.unyank", "owner", "@acme/lib@1.1.0")
}
