package server_test

import (
	"fmt"
	"net/http"
	"sync"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// memberRoles returns the role of every member of the org, by username.
func memberRoles(t *testing.T, e *servertest.Env, org string) map[string]string {
	t.Helper()
	rows, err := e.DB().Query(`SELECT u.username, m.role FROM org_members m
		JOIN orgs o ON o.id = m.org_id JOIN users u ON u.id = m.user_id WHERE o.name = $1`, org)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	out := map[string]string{}
	for rows.Next() {
		var name, role string
		if err := rows.Scan(&name, &role); err != nil {
			t.Fatal(err)
		}
		out[name] = role
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	return out
}

func transferTo(t *testing.T, e *servertest.Env, caller, username string) int {
	t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/orgs/acme/transfer", caller, map[string]string{"username": username})
	if err != nil {
		t.Fatal(err)
	}
	return r.Status
}

// setupAcme makes alice the owner of acme with bob as an admin and carol and
// dave as members; dave is registered but is not in the org.
func setupAcme(t *testing.T) (*servertest.Env, map[string]servertest.Session) {
	t.Helper()
	e := servertest.New(t)
	s := map[string]servertest.Session{}
	for _, name := range []string{"alice", "bob", "carol", "dave"} {
		s[name] = e.Register(name+"@example.com", name, "correct horse battery")
	}
	e.CreateOrg(s["alice"], "acme")
	e.AddMember(s["alice"], "acme", "bob", "admin")
	e.AddMember(s["alice"], "acme", "carol", "member")
	return e, s
}

func TestOwnerTransfersToAMember(t *testing.T) {
	e, s := setupAcme(t)
	if status := transferTo(t, e, s["alice"].Token, "carol"); status != http.StatusOK {
		t.Fatalf("transfer status %d, want 200", status)
	}
	roles := memberRoles(t, e, "acme")
	if owners := countRole(roles, "owner"); owners != 1 {
		t.Fatalf("%d owners after transfer, want exactly 1 (roles %v)", owners, roles)
	}
	if roles["carol"] != "owner" || roles["alice"] != "admin" || roles["bob"] != "admin" {
		t.Fatalf("roles after transfer = %v", roles)
	}
	rows := orgAudit(t, e, "acme")
	last := rows[len(rows)-1]
	wantRow(t, last, "org.transfer", "alice", "carol")
	for key, want := range map[string]string{"previous_role": "member", "actor_previous_role": "owner", "actor_new_role": "admin", "target_new_role": "owner"} {
		if last.Detail[key] != want {
			t.Fatalf("transfer detail %s = %v, want %q (detail %v)", key, last.Detail[key], want, last.Detail)
		}
	}
}

// The new owner can now act as owner: the old one, as admin, cannot.
func TestNewOwnerCanTransferOnAndOldOwnerCannot(t *testing.T) {
	e, s := setupAcme(t)
	transferTo(t, e, s["alice"].Token, "carol")
	if status := transferTo(t, e, s["alice"].Token, "bob"); status != http.StatusForbidden {
		t.Fatalf("old owner transferred again: status %d, want 403", status)
	}
	if status := transferTo(t, e, s["carol"].Token, "bob"); status != http.StatusOK {
		t.Fatalf("new owner transfer: status %d, want 200", status)
	}
}

func TestRefusedTransfersChangeNothing(t *testing.T) {
	e, s := setupAcme(t)
	before := memberRoles(t, e, "acme")
	auditBefore := len(orgAudit(t, e, "acme"))

	cases := []struct {
		name   string
		caller string
		target string
		want   int
	}{
		{"admin is not an owner", "bob", "carol", http.StatusForbidden},
		{"member is not an owner", "carol", "bob", http.StatusForbidden},
		{"outsider is not a member", "dave", "carol", http.StatusForbidden},
		{"target is not a member", "alice", "dave", http.StatusConflict},
		{"owner to self", "alice", "alice", http.StatusBadRequest},
	}
	for _, tc := range cases {
		if status := transferTo(t, e, s[tc.caller].Token, tc.target); status != tc.want {
			t.Fatalf("%s: status %d, want %d", tc.name, status, tc.want)
		}
	}
	if status := transferTo(t, e, s["alice"].Token, "nobody"); status != http.StatusNotFound {
		t.Fatalf("unknown user: status %d, want 404", status)
	}
	if after := memberRoles(t, e, "acme"); fmt.Sprint(after) != fmt.Sprint(before) {
		t.Fatalf("roles changed by refused transfers: %v -> %v", before, after)
	}
	if n := len(orgAudit(t, e, "acme")); n != auditBefore {
		t.Fatalf("%d audit rows after refused transfers, want %d", n, auditBefore)
	}
}

// One owner asks to hand the org to two different members at the same moment,
// 10 times over. Exactly one transfer succeeds, because the second request
// finds its caller already demoted; the org keeps two owners; and exactly one
// transfer is audited.
func TestConcurrentTransfersOneWins(t *testing.T) {
	e, s := setupAcme(t)
	for round := 0; round < 10; round++ {
		org := fmt.Sprintf("race-%d", round)
		e.CreateOrg(s["alice"], org)
		e.AddMember(s["alice"], org, "bob", "owner")
		e.AddMember(s["alice"], org, "carol", "member")
		e.AddMember(s["alice"], org, "dave", "member")

		statuses := make([]int, 2)
		var wg sync.WaitGroup
		for i, target := range []string{"carol", "dave"} {
			wg.Add(1)
			go func(i int, target string) {
				defer wg.Done()
				r, err := e.Do(http.MethodPost, "/api/v1/orgs/"+org+"/transfer", s["alice"].Token,
					map[string]string{"username": target})
				if err == nil {
					statuses[i] = r.Status
				}
			}(i, target)
		}
		wg.Wait()
		if ok := countStatus(statuses, http.StatusOK); ok != 1 {
			t.Fatalf("round %d: %d transfers succeeded, want 1 (statuses %v)", round, ok, statuses)
		}
		if owners := countRole(memberRoles(t, e, org), "owner"); owners != 2 {
			t.Fatalf("round %d: %d owners, want 2 (bob and the winner) (statuses %v)", round, owners, statuses)
		}
		if n := countAction(orgAudit(t, e, org), "org.transfer"); n != 1 {
			t.Fatalf("round %d: %d transfer audit rows, want 1", round, n)
		}
	}
}

func countStatus(statuses []int, want int) int {
	n := 0
	for _, st := range statuses {
		if st == want {
			n++
		}
	}
	return n
}

func countRole(roles map[string]string, role string) int {
	n := 0
	for _, r := range roles {
		if r == role {
			n++
		}
	}
	return n
}

func countAction(rows []auditRow, action string) int {
	n := 0
	for _, r := range rows {
		if r.Action == action {
			n++
		}
	}
	return n
}

// A non-owner gets the same refusal whether the username exists or not, so the
// endpoint cannot be used to find out which accounts exist.
func TestNonOwnerCannotProbeUsernames(t *testing.T) {
	e, s := setupAcme(t)
	for _, caller := range []string{"bob", "carol", "dave"} {
		for _, target := range []string{"nobody", "dave", "carol"} {
			if status := transferTo(t, e, s[caller].Token, target); status != http.StatusForbidden {
				t.Fatalf("%s to %s: status %d, want 403", caller, target, status)
			}
		}
	}
}
