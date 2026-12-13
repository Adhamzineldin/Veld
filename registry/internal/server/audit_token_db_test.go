package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// tokenAuditCount counts the audit rows of one action across all orgs.
func tokenAuditCount(t *testing.T, e *servertest.Env, action string) int {
	t.Helper()
	var n int
	if err := e.DB().QueryRow(`SELECT count(*) FROM audit_events WHERE action=$1`, action).Scan(&n); err != nil {
		t.Fatal(err)
	}
	return n
}

// A token created for an org is audited on that org, and its detail holds
// the name and scopes but never the token value.
func TestTokenCreateAndDeleteAreAudited(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	orgID := e.CreateOrg(alice, "acme")

	plain, id := e.CreateAPIToken(alice.Token, map[string]any{
		"name": "ci", "scopes": []string{"write"}, "org_id": orgID,
	})
	rows := orgAudit(t, e, "acme")
	if len(rows) != 2 {
		t.Fatalf("%d audit rows, want 2 (create org, create token): %+v", len(rows), rows)
	}
	wantRow(t, rows[1], "token.create", "alice", id)
	if rows[1].Detail["name"] != "ci" {
		t.Fatalf("token.create detail = %v", rows[1].Detail)
	}
	var stored string
	if err := e.DB().QueryRow(`SELECT detail::text FROM audit_events WHERE action='token.create'`).Scan(&stored); err != nil {
		t.Fatal(err)
	}
	if strings.Contains(stored, plain) {
		t.Fatal("the token value was written to the audit log")
	}

	if r, err := e.Do(http.MethodDelete, "/api/v1/tokens/"+id, alice.Token, nil); err != nil || r.Status != http.StatusNoContent {
		t.Fatalf("delete token: %d, %v", r.Status, err)
	}
	rows = orgAudit(t, e, "acme")
	if len(rows) != 3 {
		t.Fatalf("%d audit rows after delete, want 3", len(rows))
	}
	wantRow(t, rows[2], "token.delete", "alice", id)
	if rows[2].Detail["name"] != "ci" {
		t.Fatalf("token.delete detail = %v", rows[2].Detail)
	}
}

// An account token that is not bound to an org is recorded with no org.
func TestAccountTokenIsAuditedWithoutOrg(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	_, id := e.CreateAPIToken(alice.Token, map[string]any{"name": "laptop", "scopes": []string{"read"}})

	var n int
	if err := e.DB().QueryRow(`SELECT count(*) FROM audit_events WHERE action='token.create' AND target=$1 AND org_id IS NULL`, id).Scan(&n); err != nil {
		t.Fatal(err)
	}
	if n != 1 {
		t.Fatalf("%d account-level token.create rows, want 1", n)
	}
}

// Deleting a token that does not exist, or that belongs to someone else,
// removes nothing and so records nothing.
func TestUnmatchedTokenDeleteIsNotAudited(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	bob := e.Register("bob@example.com", "bob", "correct horse battery")
	_, id := e.CreateAPIToken(alice.Token, map[string]any{"name": "ci", "scopes": []string{"read"}})
	before := tokenAuditCount(t, e, "token.delete")

	for _, tc := range []struct{ caller, token string }{
		{bob.Token, id},
		{alice.Token, "00000000000000000000000000000000"},
	} {
		if _, err := e.Do(http.MethodDelete, "/api/v1/tokens/"+tc.token, tc.caller, nil); err != nil {
			t.Fatal(err)
		}
	}
	if after := tokenAuditCount(t, e, "token.delete"); after != before {
		t.Fatalf("%d token.delete rows, want %d", after, before)
	}
}

// An admin token that deletes a token it created records the deletion too.
func TestChildTokenDeleteIsAudited(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	parent, parentID := e.CreateAPIToken(alice.Token, map[string]any{"name": "admin", "scopes": []string{"admin"}})
	_, childID := e.CreateAPIToken(parent, map[string]any{"name": "child", "scopes": []string{"read"}})

	if r, err := e.Do(http.MethodDelete, "/api/v1/tokens/"+childID, parent, nil); err != nil || r.Status != http.StatusNoContent {
		t.Fatalf("delete child: %d, %v", r.Status, err)
	}
	var n int
	if err := e.DB().QueryRow(`SELECT count(*) FROM audit_events WHERE action='token.delete' AND target=$1 AND actor_id=$2`,
		childID, alice.UserID).Scan(&n); err != nil {
		t.Fatal(err)
	}
	if n != 1 {
		t.Fatalf("%d token.delete rows for the child, want 1 (parent %s)", n, parentID)
	}
}
