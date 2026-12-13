package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// tokenFixture is a user with an admin token bound to one organization, a
// child of that token and a token the session made itself.
type tokenFixture struct {
	env            *servertest.Env
	session        servertest.Session
	orgID          string // the organization the admin token is bound to
	admin          string // plain admin token
	adminID        string
	child          string // plain token the admin token created (write scope)
	childID        string
	sessionTokenID string // a read token the session created, not the admin token
}

func newTokenFixture(t *testing.T) tokenFixture {
	t.Helper()
	e := servertest.New(t)
	session := e.Register("owner@example.com", "owner", "correct horse battery")
	orgID := e.CreateOrg(session, "acme")
	admin, adminID := e.CreateAPIToken(session.Token, map[string]any{
		"name": "ci-admin", "scopes": []string{"admin"}, "org_id": orgID,
	})
	child, childID := e.CreateAPIToken(admin, map[string]any{
		"name": "child-write", "scopes": []string{"write"},
	})
	_, sessionTokenID := e.CreateAPIToken(session.Token, map[string]any{
		"name": "session-made", "scopes": []string{"read"},
	})
	return tokenFixture{env: e, session: session, orgID: orgID, admin: admin, adminID: adminID,
		child: child, childID: childID, sessionTokenID: sessionTokenID}
}

// An admin token cannot create a child that outlives it.
func TestAdminTokenChildCannotOutliveItsParent(t *testing.T) {
	f := newTokenFixture(t)
	short, _ := f.env.CreateAPIToken(f.session.Token, map[string]any{
		"name": "short-admin", "scopes": []string{"admin"}, "expires_days": 1,
	})
	r, err := f.env.Do(http.MethodPost, "/api/v1/tokens", short,
		map[string]any{"name": "too-long", "scopes": []string{"read"}, "expires_days": 30})
	if err != nil || r.Status != http.StatusForbidden {
		t.Fatalf("child outliving its parent: status %d, err %v, want 403", r.Status, err)
	}
}

// A child of an org-bound admin token is bound to the same org: a child
// asking for another org is refused, and one asking for none inherits it.
func TestAdminTokenChildIsBoundToTheParentsOrg(t *testing.T) {
	f := newTokenFixture(t)
	otherOrg := f.env.CreateOrg(f.session, "other")

	r, err := f.env.Do(http.MethodPost, "/api/v1/tokens", f.admin,
		map[string]any{"name": "wrong-org", "scopes": []string{"read"}, "org_id": otherOrg})
	if err != nil || r.Status != http.StatusForbidden {
		t.Fatalf("child for another org: status %d, err %v, want 403", r.Status, err)
	}

	_, childID := f.env.CreateAPIToken(f.admin, map[string]any{
		"name": "inherits-org", "scopes": []string{"read"},
	})
	var orgID string
	if err := f.env.DB().QueryRow(`SELECT org_id FROM tokens WHERE id=$1`, childID).Scan(&orgID); err != nil {
		t.Fatal(err)
	}
	if orgID != f.orgID {
		t.Fatalf("child bound to org %s, want the parent's %s", orgID, f.orgID)
	}
}

// An admin token lists only its children, and cannot delete a token it did
// not create. It can delete its own child, and the child then stops working.
func TestAdminTokenManagesOnlyItsChildren(t *testing.T) {
	f := newTokenFixture(t)
	r, err := f.env.Do(http.MethodGet, "/api/v1/tokens", f.admin, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("list: status %d, err %v", r.Status, err)
	}
	var tokens []struct {
		Name string `json:"name"`
	}
	r.JSON(t, &tokens)
	if len(tokens) != 1 || tokens[0].Name != "child-write" {
		t.Fatalf("admin token lists %+v, want only child-write", tokens)
	}

	r, err = f.env.Do(http.MethodDelete, "/api/v1/tokens/"+f.sessionTokenID, f.admin, nil)
	if err != nil || r.Status >= 500 {
		t.Fatalf("delete: status %d, err %v", r.Status, err)
	}
	var kept int
	if err := f.env.DB().QueryRow(`SELECT count(*) FROM tokens WHERE id=$1`, f.sessionTokenID).Scan(&kept); err != nil {
		t.Fatal(err)
	}
	if kept != 1 {
		t.Fatal("the admin token deleted a token it did not create")
	}

	r, err = f.env.Do(http.MethodDelete, "/api/v1/tokens/"+f.childID, f.admin, nil)
	if err != nil || r.Status != http.StatusNoContent {
		t.Fatalf("delete its own child: status %d, err %v, want 204", r.Status, err)
	}
	r, err = f.env.Do(http.MethodGet, "/api/v1/auth/me", f.child, nil)
	if err != nil || r.Status != http.StatusUnauthorized {
		t.Fatalf("deleted child token: status %d, err %v, want 401", r.Status, err)
	}
}

// A write token gets 403 on every token route.
func TestWriteTokenIsRefusedOnTokenRoutes(t *testing.T) {
	f := newTokenFixture(t)
	writePlain, _ := f.env.CreateAPIToken(f.session.Token, map[string]any{
		"name": "ci-write", "scopes": []string{"write"},
	})
	for _, c := range []struct{ method, path string }{
		{http.MethodGet, "/api/v1/tokens"},
		{http.MethodPost, "/api/v1/tokens"},
		{http.MethodDelete, "/api/v1/tokens/" + f.sessionTokenID},
	} {
		r, err := f.env.Do(c.method, c.path, writePlain, map[string]any{"name": "x", "scopes": []string{"read"}})
		if err != nil || r.Status != http.StatusForbidden {
			t.Fatalf("%s %s with a write token: status %d, err %v, want 403", c.method, c.path, r.Status, err)
		}
	}
}

// Deleting an admin token deletes the tokens it created with it.
func TestChildTokensDieWithTheirParent(t *testing.T) {
	f := newTokenFixture(t)
	r, err := f.env.Do(http.MethodDelete, "/api/v1/tokens/"+f.adminID, f.session.Token, nil)
	if err != nil || r.Status != http.StatusNoContent {
		t.Fatalf("delete the admin token: status %d, err %v", r.Status, err)
	}
	r, err = f.env.Do(http.MethodGet, "/api/v1/auth/me", f.child, nil)
	if err != nil || r.Status != http.StatusUnauthorized {
		t.Fatalf("child token after its parent was deleted: status %d, err %v, want 401", r.Status, err)
	}
}

// The lifetime rule is exact: a child that expires no later than its parent is
// made, one that asks for no expiry is given the parent's, and only a later one
// is refused, with the lifetime named as the reason (not scope or org).
func TestAdminTokenChildLifetimeRuleHasBothSides(t *testing.T) {
	f := newTokenFixture(t)
	short, shortID := f.env.CreateAPIToken(f.session.Token, map[string]any{
		"name": "short-admin", "scopes": []string{"admin"}, "expires_days": 2,
	})

	_, withinID := f.env.CreateAPIToken(short, map[string]any{"name": "within", "scopes": []string{"read"}, "expires_days": 1})
	_, noExpiryID := f.env.CreateAPIToken(short, map[string]any{"name": "no-expiry", "scopes": []string{"read"}})
	var parentExp, withinExp, noExpiryExp *string
	for id, dst := range map[string]**string{shortID: nil, withinID: &withinExp, noExpiryID: &noExpiryExp} {
		var s *string
		if err := f.env.DB().QueryRow(`SELECT to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US') FROM tokens WHERE id=$1`, id).Scan(&s); err != nil {
			t.Fatal(err)
		}
		if dst == nil {
			parentExp = s
		} else {
			*dst = s
		}
	}
	if withinExp == nil || parentExp == nil || *withinExp >= *parentExp {
		t.Fatalf("child within the parent's lifetime: expires %v, parent %v", withinExp, parentExp)
	}
	if noExpiryExp == nil || *noExpiryExp != *parentExp {
		t.Fatalf("child with no expiry: expires %v, want the parent's %v", noExpiryExp, parentExp)
	}

	r, err := f.env.Do(http.MethodPost, "/api/v1/tokens", short,
		map[string]any{"name": "too-long", "scopes": []string{"read"}, "expires_days": 30})
	if err != nil || r.Status != http.StatusForbidden {
		t.Fatalf("child outliving its parent: status %d, err %v, want 403", r.Status, err)
	}
	if !strings.Contains(string(r.Body), "expires after") {
		t.Fatalf("403 body %s does not name the lifetime as the reason", r.Body)
	}
}
