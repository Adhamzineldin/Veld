package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

type inviteJSON struct {
	ID        string `json:"id"`
	Org       string `json:"org"`
	Invitee   string `json:"invitee"`
	Role      string `json:"role"`
	InvitedBy string `json:"invited_by"`
	ExpiresAt string `json:"expires_at"`
}

func invitedFixture(t *testing.T) (*servertest.Env, map[string]servertest.Session) {
	t.Helper()
	e := servertest.New(t)
	s := map[string]servertest.Session{}
	for _, name := range []string{"alice", "bob", "carol", "dave"} {
		s[name] = e.Register(name+"@example.com", name, "correct horse battery")
	}
	e.CreateOrg(s["alice"], "acme")
	return e, s
}

func invite(t *testing.T, e *servertest.Env, tok, org, user, role string) servertest.Response {
	t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/orgs/"+org+"/invitations", tok,
		map[string]string{"username": user, "role": role})
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func listInvites(t *testing.T, e *servertest.Env, path, tok string) []inviteJSON {
	t.Helper()
	r, err := e.Do(http.MethodGet, path, tok, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("GET %s: status %d, %v: %s", path, r.Status, err, r.Body)
	}
	var out []inviteJSON
	r.JSON(t, &out)
	return out
}

func status(t *testing.T, e *servertest.Env, method, path, tok string, body any) int {
	t.Helper()
	r, err := e.Do(method, path, tok, body)
	if err != nil {
		t.Fatal(err)
	}
	return r.Status
}

// The old endpoint no longer adds a member: it creates an invitation (202) and
// the person is not a member until they accept.
func TestLegacyAddMemberCreatesAnInvitation(t *testing.T) {
	e, s := invitedFixture(t)
	r, err := e.Do(http.MethodPost, "/api/v1/orgs/acme/members", s["alice"].Token,
		map[string]string{"username": "bob", "role": "admin"})
	if err != nil || r.Status != http.StatusAccepted {
		t.Fatalf("status %d, %v: %s; want 202", r.Status, err, r.Body)
	}
	var inv inviteJSON
	r.JSON(t, &inv)
	if inv.ID == "" || inv.Org != "acme" || inv.Invitee != "bob" || inv.Role != "admin" || inv.InvitedBy != "alice" {
		t.Fatalf("invitation %+v", inv)
	}
	if roles := memberRoles(t, e, "acme"); roles["bob"] != "" {
		t.Fatalf("bob is a member before accepting: %v", roles)
	}
	if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/accept", s["bob"].Token, nil); st != http.StatusOK {
		t.Fatalf("accept status %d", st)
	}
	if roles := memberRoles(t, e, "acme"); roles["bob"] != "admin" {
		t.Fatalf("roles after accepting: %v", roles)
	}
	if left := listInvites(t, e, "/api/v1/invitations", s["bob"].Token); len(left) != 0 {
		t.Fatalf("invitation still pending after accept: %v", left)
	}
}

// For an existing member the old endpoint still changes the role (200).
func TestLegacyAddMemberStillChangesAnExistingRole(t *testing.T) {
	e, s := invitedFixture(t)
	e.AddMember(s["alice"], "acme", "bob", "member")
	r, err := e.Do(http.MethodPost, "/api/v1/orgs/acme/members", s["alice"].Token,
		map[string]string{"username": "bob", "role": "admin"})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("status %d, %v: %s; want 200", r.Status, err, r.Body)
	}
	if roles := memberRoles(t, e, "acme"); roles["bob"] != "admin" {
		t.Fatalf("roles: %v", roles)
	}
}

func TestInvitationConflicts(t *testing.T) {
	e, s := invitedFixture(t)
	if r := invite(t, e, s["alice"].Token, "acme", "bob", "member"); r.Status != http.StatusCreated {
		t.Fatalf("first invite %d: %s", r.Status, r.Body)
	}
	if r := invite(t, e, s["alice"].Token, "acme", "bob", "member"); r.Status != http.StatusConflict {
		t.Fatalf("second invite %d, want 409", r.Status)
	}
	if st := status(t, e, http.MethodPost, "/api/v1/orgs/acme/members", s["alice"].Token,
		map[string]string{"username": "bob", "role": "member"}); st != http.StatusConflict {
		t.Fatalf("legacy second invite %d, want 409", st)
	}
	if r := invite(t, e, s["alice"].Token, "acme", "alice", "member"); r.Status != http.StatusConflict {
		t.Fatalf("inviting a member %d, want 409", r.Status)
	}
	if r := invite(t, e, s["alice"].Token, "acme", "nobody", "member"); r.Status != http.StatusNotFound {
		t.Fatalf("unknown user %d, want 404", r.Status)
	}
	if r := invite(t, e, s["alice"].Token, "acme", "carol", "boss"); r.Status != http.StatusBadRequest {
		t.Fatalf("bad role %d, want 400", r.Status)
	}
}

func TestOnlyManagersInviteAndAdminsCannotInviteOwners(t *testing.T) {
	e, s := invitedFixture(t)
	e.AddMember(s["alice"], "acme", "bob", "admin")
	e.AddMember(s["alice"], "acme", "carol", "member")
	for _, target := range []string{"dave", "nobody"} {
		if r := invite(t, e, s["carol"].Token, "acme", target, "member"); r.Status != http.StatusForbidden {
			t.Fatalf("member invites %s: %d, want 403", target, r.Status)
		}
		if r := invite(t, e, s["dave"].Token, "acme", target, "member"); r.Status != http.StatusForbidden {
			t.Fatalf("outsider invites %s: %d, want 403", target, r.Status)
		}
	}
	if r := invite(t, e, s["bob"].Token, "acme", "dave", "owner"); r.Status != http.StatusForbidden {
		t.Fatalf("admin invites an owner: %d, want 403", r.Status)
	}
	if r := invite(t, e, s["bob"].Token, "acme", "dave", "member"); r.Status != http.StatusCreated {
		t.Fatalf("admin invites a member: %d", r.Status)
	}
}

func TestInviteeSeesOnlyOwnInvitationsAndNoMemberEmails(t *testing.T) {
	e, s := invitedFixture(t)
	r := invite(t, e, s["alice"].Token, "acme", "bob", "member")
	var inv inviteJSON
	r.JSON(t, &inv)
	invite(t, e, s["alice"].Token, "acme", "carol", "member")

	mine := listInvites(t, e, "/api/v1/invitations", s["bob"].Token)
	if len(mine) != 1 || mine[0].ID != inv.ID {
		t.Fatalf("bob sees %v", mine)
	}
	// The org page does not list invitees as members and shows bob no emails.
	resp, err := e.Do(http.MethodGet, "/api/v1/orgs/acme", s["bob"].Token, nil)
	if err != nil || resp.Status != http.StatusOK {
		t.Fatal(resp.Status, err)
	}
	if strings.Contains(string(resp.Body), "alice@example.com") || strings.Contains(string(resp.Body), "carol") {
		t.Fatalf("invitee sees member data before accepting: %s", resp.Body)
	}
	if strings.Contains(string(r.Body), "@example.com") {
		t.Fatalf("invitation carries an e-mail address: %s", r.Body)
	}
	// Others cannot act on bob's invitation.
	for _, who := range []string{"carol", "dave", "alice"} {
		if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/accept", s[who].Token, nil); st != http.StatusNotFound {
			t.Fatalf("%s accepts bob's invitation: %d, want 404", who, st)
		}
		if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/decline", s[who].Token, nil); st != http.StatusNotFound {
			t.Fatalf("%s declines bob's invitation: %d, want 404", who, st)
		}
	}
	// After accepting bob sees emails.
	if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/accept", s["bob"].Token, nil); st != http.StatusOK {
		t.Fatalf("accept %d", st)
	}
	resp, _ = e.Do(http.MethodGet, "/api/v1/orgs/acme", s["bob"].Token, nil)
	if !strings.Contains(string(resp.Body), "alice@example.com") {
		t.Fatalf("a member does not see member emails: %s", resp.Body)
	}
}

func TestDeclineRemovesTheInvitation(t *testing.T) {
	e, s := invitedFixture(t)
	var inv inviteJSON
	invite(t, e, s["alice"].Token, "acme", "bob", "member").JSON(t, &inv)
	if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/decline", s["bob"].Token, nil); st != http.StatusNoContent {
		t.Fatalf("decline %d", st)
	}
	if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/accept", s["bob"].Token, nil); st != http.StatusNotFound {
		t.Fatalf("accept after decline %d, want 404", st)
	}
	if roles := memberRoles(t, e, "acme"); roles["bob"] != "" {
		t.Fatalf("declined invitee is a member: %v", roles)
	}
	// A fresh invitation is possible again.
	if r := invite(t, e, s["alice"].Token, "acme", "bob", "member"); r.Status != http.StatusCreated {
		t.Fatalf("re-invite %d", r.Status)
	}
}

func TestAdminsListAndCancelPendingInvitations(t *testing.T) {
	e, s := invitedFixture(t)
	e.AddMember(s["alice"], "acme", "carol", "member")
	var inv inviteJSON
	invite(t, e, s["alice"].Token, "acme", "bob", "member").JSON(t, &inv)
	if got := listInvites(t, e, "/api/v1/orgs/acme/invitations", s["alice"].Token); len(got) != 1 || got[0].ID != inv.ID {
		t.Fatalf("org list %v", got)
	}
	for _, who := range []string{"carol", "dave", "bob"} {
		if st := status(t, e, http.MethodGet, "/api/v1/orgs/acme/invitations", s[who].Token, nil); st != http.StatusForbidden {
			t.Fatalf("%s lists org invitations: %d, want 403", who, st)
		}
		if st := status(t, e, http.MethodDelete, "/api/v1/orgs/acme/invitations/"+inv.ID, s[who].Token, nil); st != http.StatusForbidden {
			t.Fatalf("%s cancels: %d, want 403", who, st)
		}
	}
	if st := status(t, e, http.MethodDelete, "/api/v1/orgs/acme/invitations/"+inv.ID, s["alice"].Token, nil); st != http.StatusNoContent {
		t.Fatalf("cancel %d", st)
	}
	if st := status(t, e, http.MethodDelete, "/api/v1/orgs/acme/invitations/"+inv.ID, s["alice"].Token, nil); st != http.StatusNotFound {
		t.Fatalf("second cancel %d, want 404", st)
	}
	if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/accept", s["bob"].Token, nil); st != http.StatusNotFound {
		t.Fatalf("accept after cancel %d, want 404", st)
	}
}

func TestExpiredInvitationIsGoneAndCanBeReplaced(t *testing.T) {
	e, s := invitedFixture(t)
	var inv inviteJSON
	invite(t, e, s["alice"].Token, "acme", "bob", "member").JSON(t, &inv)
	if _, err := e.DB().Exec(`UPDATE org_invitations SET expires_at = now() - interval '1 minute'`); err != nil {
		t.Fatal(err)
	}
	if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/accept", s["bob"].Token, nil); st != http.StatusGone {
		t.Fatalf("accept expired %d, want 410", st)
	}
	if roles := memberRoles(t, e, "acme"); roles["bob"] != "" {
		t.Fatalf("expired invitation made bob a member")
	}
	invite(t, e, s["alice"].Token, "acme", "carol", "member")
	if _, err := e.DB().Exec(`UPDATE org_invitations SET expires_at = now() - interval '1 minute'`); err != nil {
		t.Fatal(err)
	}
	if got := listInvites(t, e, "/api/v1/invitations", s["carol"].Token); len(got) != 0 {
		t.Fatalf("expired invitation listed: %v", got)
	}
	if r := invite(t, e, s["alice"].Token, "acme", "carol", "member"); r.Status != http.StatusCreated {
		t.Fatalf("re-invite after expiry %d", r.Status)
	}
}

func TestInvitationExpiresAfterFourteenDays(t *testing.T) {
	e, s := invitedFixture(t)
	invite(t, e, s["alice"].Token, "acme", "bob", "member")
	var days float64
	err := e.DB().QueryRow(`SELECT EXTRACT(EPOCH FROM (expires_at - created_at))/86400 FROM org_invitations`).Scan(&days)
	if err != nil || days < 13.99 || days > 14.01 {
		t.Fatalf("lifetime %v days, %v; want 14", days, err)
	}
}

// If the inviter lost the right to grant the role before the invitee accepts,
// the invitation is void.
func TestInvitationFromAFormerAdminIsVoid(t *testing.T) {
	e, s := invitedFixture(t)
	e.AddMember(s["alice"], "acme", "bob", "admin")
	var inv inviteJSON
	invite(t, e, s["bob"].Token, "acme", "carol", "member").JSON(t, &inv)
	if st := status(t, e, http.MethodDelete, "/api/v1/orgs/acme/members/bob", s["alice"].Token, nil); st != http.StatusNoContent {
		t.Fatalf("remove bob %d", st)
	}
	if st := status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/accept", s["carol"].Token, nil); st != http.StatusConflict {
		t.Fatalf("accept stale invitation %d, want 409", st)
	}
	if roles := memberRoles(t, e, "acme"); roles["carol"] != "" {
		t.Fatalf("stale invitation made carol a member")
	}
}

func TestAcceptingIsAuditedAsMemberAdd(t *testing.T) {
	e, s := invitedFixture(t)
	e.AddMember(s["alice"], "acme", "bob", "member")
	var inv inviteJSON
	invite(t, e, s["alice"].Token, "acme", "carol", "member").JSON(t, &inv)
	status(t, e, http.MethodPost, "/api/v1/invitations/"+inv.ID+"/decline", s["carol"].Token, nil)
	rows := orgAudit(t, e, "acme")
	if len(rows) != 2 || rows[1].Action != "member.add" || rows[1].Actor != "alice" || rows[1].Target != "bob" || rows[1].Detail["via"] != "invitation" {
		t.Fatalf("audit rows %+v; want org.create and one member.add by the inviter (a declined invitation leaves no row)", rows)
	}
}

func TestInvitationCreationIsRateLimited(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{Invitations: 2})
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	for _, n := range []string{"bob", "carol", "dave"} {
		e.Register(n+"@example.com", n, "correct horse battery")
	}
	e.CreateOrg(alice, "acme")
	for i, n := range []string{"bob", "carol"} {
		if r := invite(t, e, alice.Token, "acme", n, "member"); r.Status != http.StatusCreated {
			t.Fatalf("invite %d: %d", i, r.Status)
		}
	}
	r := invite(t, e, alice.Token, "acme", "dave", "member")
	if r.Status != http.StatusTooManyRequests || r.Header.Get("Retry-After") == "" {
		t.Fatalf("third invite %d, want 429 with Retry-After", r.Status)
	}
}

func TestInvitationMailIsSentOnlyWithEmailConfigured(t *testing.T) {
	mail := startCapturingSMTP(t)
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		c.Email = email.Config{Host: mail.Host, Port: mail.Port, From: "Veld <noreply@veld.test>"}
	})
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	e.Register("bob@example.com", "bob", "correct horse battery")
	if _, err := e.DB().Exec(`UPDATE users SET email_verified=true`); err != nil {
		t.Fatal(err)
	}
	e.CreateOrg(alice, "acme")
	if r := invite(t, e, alice.Token, "acme", "bob", "member"); r.Status != http.StatusCreated {
		t.Fatalf("invite %d: %s", r.Status, r.Body)
	}
	got := mail.waitFor(t, "invitation to acme", 1)
	if len(got) != 1 || got[0].To != "bob@example.com" {
		t.Fatalf("mails %+v", got)
	}
}

func TestInvitationMailEscapesValues(t *testing.T) {
	body := email.InvitationEmail(`<b>x</b>`, `<script>o</script>`, `"><i>`, `member`, `http://h/#/a?b=1&c=<2>`)
	for _, bad := range []string{"<script>", "<b>x", "<i>", "<2>"} {
		if strings.Contains(body, bad) {
			t.Fatalf("unescaped %q in %s", bad, body)
		}
	}
}

func TestNoMailWithoutEmailConfigured(t *testing.T) {
	e, s := invitedFixture(t) // no SMTP: nothing to send to, and the invite still works
	if r := invite(t, e, s["alice"].Token, "acme", "bob", "member"); r.Status != http.StatusCreated {
		t.Fatalf("invite %d", r.Status)
	}
}
