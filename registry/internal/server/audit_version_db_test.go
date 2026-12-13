package server_test

import (
	"net/http"
	"strings"
	"sync"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// Publish, deprecate and unpublish are audited on the org, with the version
// as the target. Refused or missing versions record nothing.
func TestVersionChangesAreAudited(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.CreateOrg(alice, "acme")

	e.PublishOK(alice, "acme", "pkg", "1.0.0")
	rows := orgAudit(t, e, "acme")
	if len(rows) != 2 {
		t.Fatalf("%d audit rows after publish, want 2: %+v", len(rows), rows)
	}
	wantRow(t, rows[1], "package.publish", "alice", "@acme/pkg@1.0.0")
	if rows[1].Detail["sha256"] == nil || rows[1].Detail["size"] == nil {
		t.Fatalf("publish detail = %v", rows[1].Detail)
	}

	if r, err := e.Publish(alice, "acme", "pkg", "1.0.0", servertest.Tarball(t, "acme", "pkg", "1.0.0", "model B { id: string }\n")); err != nil || r.Status != http.StatusConflict {
		t.Fatalf("republish: %d, %v; want 409", r.Status, err)
	}

	r, err := e.Do(http.MethodPost, "/api/v1/packages/acme/pkg/1.0.0/deprecate", alice.Token, map[string]string{"message": "use 2.0"})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("deprecate: %d, %v", r.Status, err)
	}
	if r, err := e.Do(http.MethodPost, "/api/v1/packages/acme/pkg/9.9.9/deprecate", alice.Token, map[string]string{"message": "x"}); err != nil || r.Status != http.StatusNotFound {
		t.Fatalf("deprecate missing: %d, %v; want 404", r.Status, err)
	}
	rows = orgAudit(t, e, "acme")
	if len(rows) != 3 {
		t.Fatalf("%d audit rows after deprecate, want 3: %+v", len(rows), rows)
	}
	wantRow(t, rows[2], "version.deprecate", "alice", "@acme/pkg@1.0.0")
	if rows[2].Detail["message"] != "use 2.0" {
		t.Fatalf("deprecate detail = %v", rows[2].Detail)
	}

	if r, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/pkg/1.0.0", alice.Token, nil); err != nil || r.Status != http.StatusNoContent {
		t.Fatalf("unpublish: %d, %v", r.Status, err)
	}
	if r, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/pkg/1.0.0", alice.Token, nil); err != nil || r.Status != http.StatusNotFound {
		t.Fatalf("second unpublish: %d, %v; want 404", r.Status, err)
	}
	rows = orgAudit(t, e, "acme")
	if len(rows) != 4 {
		t.Fatalf("%d audit rows after unpublish, want 4: %+v", len(rows), rows)
	}
	wantRow(t, rows[3], "version.delete", "alice", "@acme/pkg@1.0.0")
}

// The audit detail of a publish never holds the upload's contents or a token.
func TestPublishAuditHasNoSecrets(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.CreateOrg(alice, "acme")
	e.PublishOK(alice, "acme", "pkg", "1.0.0")
	var detail string
	if err := e.DB().QueryRow(`SELECT detail::text FROM audit_events WHERE action='package.publish'`).Scan(&detail); err != nil {
		t.Fatal(err)
	}
	if strings.Contains(detail, alice.Token) || strings.Contains(detail, "model A") {
		t.Fatalf("publish detail leaks data: %s", detail)
	}
}

// Two unpublishes of one version at the same moment: one deletes it and is
// audited once, the other finds nothing and records nothing.
func TestConcurrentUnpublishIsAuditedOnce(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.CreateOrg(alice, "acme")
	for i := 0; i < 10; i++ {
		version := "1.0." + string(rune('0'+i))
		e.PublishOK(alice, "acme", "pkg", version)
		var wg sync.WaitGroup
		statuses := make([]int, 2)
		for j := range statuses {
			wg.Add(1)
			go func(j int) {
				defer wg.Done()
				r, err := e.Do(http.MethodDelete, "/api/v1/packages/acme/pkg/"+version, alice.Token, nil)
				if err == nil {
					statuses[j] = r.Status
				}
			}(j)
		}
		wg.Wait()
		var n int
		if err := e.DB().QueryRow(`SELECT count(*) FROM audit_events WHERE action='version.delete' AND target=$1`,
			"@acme/pkg@"+version).Scan(&n); err != nil {
			t.Fatal(err)
		}
		if n != 1 {
			t.Fatalf("version %s: %d delete rows, want 1 (statuses %v)", version, n, statuses)
		}
	}
}
