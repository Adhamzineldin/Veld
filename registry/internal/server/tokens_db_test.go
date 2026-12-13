package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// An admin-scoped API token manages only its own children: it creates tokens
// no stronger than itself, lists and deletes only those, and the children die
// with it. A write token gets 403 on every token route.
func TestAdminTokenOnlyManagesItsChildren(t *testing.T) {
	e := servertest.New(t)
	session := e.Register("owner@example.com", "owner", "correct horse battery")

	adminPlain, adminID := e.CreateAPIToken(session.Token, map[string]any{
		"name": "ci-admin", "scopes": []string{"admin"},
	})
	childPlain, _ := e.CreateAPIToken(adminPlain, map[string]any{
		"name": "child-write", "scopes": []string{"write"},
	})
	_, sessionTokenID := e.CreateAPIToken(session.Token, map[string]any{
		"name": "session-made", "scopes": []string{"read"},
	})

	t.Run("a child cannot outlive its parent", func(t *testing.T) {
		shortPlain, _ := e.CreateAPIToken(session.Token, map[string]any{
			"name": "short-admin", "scopes": []string{"admin"}, "expires_days": 1,
		})
		r, err := e.Do(http.MethodPost, "/api/v1/tokens", shortPlain,
			map[string]any{"name": "too-long", "scopes": []string{"read"}, "expires_days": 30})
		if err != nil || r.Status != http.StatusForbidden {
			t.Fatalf("child outliving its parent: status %d, err %v, want 403", r.Status, err)
		}
	})

	t.Run("the admin token lists only its children", func(t *testing.T) {
		r, err := e.Do(http.MethodGet, "/api/v1/tokens", adminPlain, nil)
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
	})

	t.Run("the admin token cannot delete a token it did not create", func(t *testing.T) {
		r, err := e.Do(http.MethodDelete, "/api/v1/tokens/"+sessionTokenID, adminPlain, nil)
		if err != nil || r.Status >= 500 {
			t.Fatalf("delete: status %d, err %v", r.Status, err)
		}
		var kept int
		if err := e.DB().QueryRow(`SELECT count(*) FROM tokens WHERE id=$1`, sessionTokenID).Scan(&kept); err != nil {
			t.Fatal(err)
		}
		if kept != 1 {
			t.Fatal("the admin token deleted a token it did not create")
		}
	})

	t.Run("a write token gets 403 on the token routes", func(t *testing.T) {
		writePlain, _ := e.CreateAPIToken(session.Token, map[string]any{
			"name": "ci-write", "scopes": []string{"write"},
		})
		for _, c := range []struct{ method, path string }{
			{http.MethodGet, "/api/v1/tokens"},
			{http.MethodPost, "/api/v1/tokens"},
			{http.MethodDelete, "/api/v1/tokens/" + sessionTokenID},
		} {
			r, err := e.Do(c.method, c.path, writePlain, map[string]any{"name": "x", "scopes": []string{"read"}})
			if err != nil || r.Status != http.StatusForbidden {
				t.Fatalf("%s %s with a write token: status %d, err %v, want 403", c.method, c.path, r.Status, err)
			}
		}
	})

	t.Run("children die with their parent", func(t *testing.T) {
		r, err := e.Do(http.MethodDelete, "/api/v1/tokens/"+adminID, session.Token, nil)
		if err != nil || r.Status != http.StatusNoContent {
			t.Fatalf("delete the admin token: status %d, err %v", r.Status, err)
		}
		r, err = e.Do(http.MethodGet, "/api/v1/auth/me", childPlain, nil)
		if err != nil || r.Status != http.StatusUnauthorized {
			t.Fatalf("child token after its parent was deleted: status %d, err %v, want 401", r.Status, err)
		}
	})
}
