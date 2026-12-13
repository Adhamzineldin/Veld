package server_test

import (
	"encoding/json"
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// auditRow is one audit_events row of an org, as the tests read it.
type auditRow struct {
	Action, Actor, Target, IP string
	Detail                    map[string]any
}

// orgAudit returns the audit rows of the org named name, oldest first.
func orgAudit(t *testing.T, e *servertest.Env, name string) []auditRow {
	t.Helper()
	rows, err := e.DB().Query(`
		SELECT a.action, COALESCE(u.username,''), a.target, a.ip, a.detail::text
		FROM audit_events a
		JOIN orgs o ON o.id = a.org_id
		LEFT JOIN users u ON u.id = a.actor_id
		WHERE o.name = $1 ORDER BY a.id`, name)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	var out []auditRow
	for rows.Next() {
		var r auditRow
		var detail string
		if err := rows.Scan(&r.Action, &r.Actor, &r.Target, &r.IP, &detail); err != nil {
			t.Fatal(err)
		}
		if err := json.Unmarshal([]byte(detail), &r.Detail); err != nil {
			t.Fatalf("detail %q: %v", detail, err)
		}
		out = append(out, r)
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	return out
}

func wantRow(t *testing.T, got auditRow, action, actor, target string) {
	t.Helper()
	if got.Action != action || got.Actor != actor || got.Target != target {
		t.Fatalf("row = %s by %q on %q, want %s by %q on %q", got.Action, got.Actor, got.Target, action, actor, target)
	}
	if got.IP != "127.0.0.1" {
		t.Fatalf("ip = %q, want 127.0.0.1", got.IP)
	}
}

func TestOrgCreateIsAudited(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.CreateOrg(alice, "acme")

	rows := orgAudit(t, e, "acme")
	if len(rows) != 1 {
		t.Fatalf("%d audit rows, want 1", len(rows))
	}
	wantRow(t, rows[0], "org.create", "alice", "acme")
}

func TestMemberChangesAreAudited(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.Register("bob@example.com", "bob", "correct horse battery")
	e.CreateOrg(alice, "acme")

	e.AddMember(alice, "acme", "bob", "member")
	e.AddMember(alice, "acme", "bob", "member") // same role: no change, no row
	e.AddMember(alice, "acme", "bob", "admin")
	e.Do(http.MethodDelete, "/api/v1/orgs/acme/members/bob", alice.Token, nil)

	rows := orgAudit(t, e, "acme")
	if len(rows) != 4 {
		t.Fatalf("%d audit rows, want 4 (create, add, role change, remove): %+v", len(rows), rows)
	}
	wantRow(t, rows[1], "member.add", "alice", "bob")
	wantRow(t, rows[2], "member.role", "alice", "bob")
	wantRow(t, rows[3], "member.remove", "alice", "bob")
	if rows[2].Detail["role"] != "admin" || rows[2].Detail["previous_role"] != "member" {
		t.Fatalf("role change detail = %v", rows[2].Detail)
	}
	if rows[3].Detail["previous_role"] != "admin" {
		t.Fatalf("remove detail = %v", rows[3].Detail)
	}
}

// A refused change and a removal of a non-member change nothing, so they
// leave no audit row.
func TestRefusedMemberChangesAreNotAudited(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.Register("bob@example.com", "bob", "correct horse battery")
	bob := e.Login("bob@example.com", "correct horse battery")
	e.Register("carol@example.com", "carol", "correct horse battery")
	e.CreateOrg(alice, "acme")
	e.AddMember(alice, "acme", "bob", "member")
	before := len(orgAudit(t, e, "acme"))

	r, err := e.Do(http.MethodPost, "/api/v1/orgs/acme/members", bob.Token,
		map[string]string{"username": "carol", "role": "member"})
	if err != nil || r.Status != http.StatusForbidden {
		t.Fatalf("member adding a member: status %d, %v; want 403", r.Status, err)
	}
	if _, err := e.Do(http.MethodDelete, "/api/v1/orgs/acme/members/carol", alice.Token, nil); err != nil {
		t.Fatal(err)
	}
	if after := len(orgAudit(t, e, "acme")); after != before {
		t.Fatalf("%d audit rows after refused changes, want %d", after, before)
	}
}

// The audit target is the account as stored, not the spelling in the request.
func TestAuditTargetIsTheStoredUsername(t *testing.T) {
	e, s := setupAcme(t)
	e.AddMember(s["alice"], "acme", "BOB", "member")
	e.AddMember(s["alice"], "acme", "Carol", "admin")
	if status := transferTo(t, e, s["alice"].Token, "CAROL"); status != http.StatusOK {
		t.Fatalf("transfer status %d, want 200", status)
	}
	rows := orgAudit(t, e, "acme")
	wantRow(t, rows[len(rows)-1], "org.transfer", "alice", "carol")
	var roleRows []auditRow
	for _, r := range rows {
		if r.Action == "member.role" {
			roleRows = append(roleRows, r)
		}
	}
	if len(roleRows) != 2 {
		t.Fatalf("%d member.role rows, want 2", len(roleRows))
	}
	wantRow(t, roleRows[0], "member.role", "alice", "bob")
	wantRow(t, roleRows[1], "member.role", "alice", "carol")
}
