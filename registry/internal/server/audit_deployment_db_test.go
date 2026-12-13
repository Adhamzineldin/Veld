package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// Recording a deployment is audited on the org, with the environment, the
// version and the version it replaced. A refused record writes nothing.
func TestDeploymentRecordsAreAudited(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "lib", "1.0.0")
	e.PublishOK(owner, "acme", "lib", "1.1.0")
	base := len(orgAudit(t, e, "acme"))

	if s := recordDeployment(t, e, owner.Token, "Prod!", "1.0.0"); s != http.StatusBadRequest {
		t.Fatalf("bad environment: status %d", s)
	}
	if s := recordDeployment(t, e, owner.Token, "prod", "9.9.9"); s != http.StatusNotFound {
		t.Fatalf("missing version: status %d", s)
	}
	if rows := orgAudit(t, e, "acme"); len(rows) != base {
		t.Fatalf("refused records wrote %d rows: %+v", len(rows)-base, rows[base:])
	}

	for _, v := range []string{"1.0.0", "1.1.0"} {
		if s := recordDeployment(t, e, owner.Token, "prod", v); s != http.StatusOK {
			t.Fatalf("record %s: status %d", v, s)
		}
	}
	rows := orgAudit(t, e, "acme")
	if len(rows) != base+2 {
		t.Fatalf("%d rows, want %d: %+v", len(rows), base+2, rows[base:])
	}
	wantRow(t, rows[base], "deployment.record", "owner", "@acme/lib")
	if d := rows[base].Detail; d["environment"] != "prod" || d["version"] != "1.0.0" || d["previous"] != "" {
		t.Fatalf("first detail = %v", d)
	}
	wantRow(t, rows[base+1], "deployment.record", "owner", "@acme/lib")
	if d := rows[base+1].Detail; d["version"] != "1.1.0" || d["previous"] != "1.0.0" {
		t.Fatalf("second detail = %v", d)
	}
}
