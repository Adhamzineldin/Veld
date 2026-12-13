package server_test

import (
	"encoding/json"
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

type auditPageBody struct {
	Events []struct {
		ID     int64  `json:"id"`
		Action string `json:"action"`
		Actor  string `json:"actor"`
		Target string `json:"target"`
	} `json:"events"`
	NextCursor string `json:"next_cursor"`
}

func getAudit(t *testing.T, e *servertest.Env, token, query string) (int, auditPageBody) {
	t.Helper()
	r, err := e.Do(http.MethodGet, "/api/v1/orgs/acme/audit"+query, token, nil)
	if err != nil {
		t.Fatal(err)
	}
	var page auditPageBody
	if r.Status == http.StatusOK {
		r.JSON(t, &page)
	}
	return r.Status, page
}

// An owner reads the log newest first, page by page, with next_cursor on
// every page but the last.
func TestOwnerReadsAuditPagesNewestFirst(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.Register("bob@example.com", "bob", "correct horse battery")
	e.CreateOrg(alice, "acme")
	e.AddMember(alice, "acme", "bob", "member")
	e.AddMember(alice, "acme", "bob", "admin")

	status, first := getAudit(t, e, alice.Token, "?limit=2")
	if status != http.StatusOK || len(first.Events) != 2 || first.NextCursor == "" {
		t.Fatalf("first page: %d %+v", status, first)
	}
	if first.Events[0].Action != "member.role" || first.Events[1].Action != "member.add" {
		t.Fatalf("first page order = %s, %s", first.Events[0].Action, first.Events[1].Action)
	}
	_, second := getAudit(t, e, alice.Token, "?limit=2&cursor="+first.NextCursor)
	if len(second.Events) != 1 || second.Events[0].Action != "org.create" || second.NextCursor != "" {
		t.Fatalf("second page = %+v", second)
	}
	if second.Events[0].Actor != "alice" || second.Events[0].Target != "acme" {
		t.Fatalf("org.create row = %+v", second.Events[0])
	}
}

// An empty page is an empty list, not null.
func TestAuditEmptyPageIsAnEmptyList(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.CreateOrg(alice, "acme")
	r, err := e.Do(http.MethodGet, "/api/v1/orgs/acme/audit?cursor=1", alice.Token, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("status %d, %v", r.Status, err)
	}
	var raw map[string]json.RawMessage
	r.JSON(t, &raw)
	if string(raw["events"]) != "[]" {
		t.Fatalf("events = %s, want []", raw["events"])
	}
}

// Only owners read the log: admins, members and strangers are refused.
func TestOnlyOwnersReadTheAuditLog(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	bob := e.Register("bob@example.com", "bob", "correct horse battery")
	carol := e.Register("carol@example.com", "carol", "correct horse battery")
	e.CreateOrg(alice, "acme")
	e.AddMember(alice, "acme", "bob", "admin")
	e.AddMember(alice, "acme", "carol", "member")

	for name, s := range map[string]servertest.Session{"admin": bob, "member": carol} {
		if status, _ := getAudit(t, e, s.Token, ""); status != http.StatusForbidden {
			t.Fatalf("%s read the audit log: status %d, want 403", name, status)
		}
	}
	stranger := e.Register("dave@example.com", "dave", "correct horse battery")
	if status, _ := getAudit(t, e, stranger.Token, ""); status != http.StatusForbidden {
		t.Fatalf("stranger read the audit log: status %d, want 403", status)
	}
	if status, _ := getAudit(t, e, "", ""); status != http.StatusUnauthorized {
		t.Fatalf("anonymous read: status %d, want 401", status)
	}
}

// A token without the admin scope cannot read the log, even for an owner.
func TestReadScopeTokenCannotReadAuditLog(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.CreateOrg(alice, "acme")
	plain, _ := e.CreateAPIToken(alice.Token, map[string]any{"name": "r", "scopes": []string{"read"}})
	if status, _ := getAudit(t, e, plain, ""); status != http.StatusForbidden {
		t.Fatalf("read-scoped token: status %d, want 403", status)
	}
}

// Bad paging parameters are refused before the database is asked.
func TestAuditPagingParametersAreValidated(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.CreateOrg(alice, "acme")
	for _, q := range []string{"?limit=0", "?limit=201", "?limit=abc", "?cursor=abc", "?cursor=-4", "?cursor=0"} {
		if status, _ := getAudit(t, e, alice.Token, q); status != http.StatusBadRequest {
			t.Fatalf("%s: status %d, want 400", q, status)
		}
	}
	if status, _ := getAudit(t, e, alice.Token, "?limit=200"); status != http.StatusOK {
		t.Fatalf("limit 200: status %d, want 200", status)
	}
}
