package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// withCookie sends one request carrying the session JWT as the browser cookie.
func withCookie(t *testing.T, e *servertest.Env, method, path, jwt string) *http.Response {
	t.Helper()
	req, err := http.NewRequest(method, e.URL+path, nil)
	if err != nil {
		t.Fatal(err)
	}
	req.AddCookie(&http.Cookie{Name: "veld_session", Value: jwt})
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = resp.Body.Close() })
	return resp
}

func clearsSessionCookie(resp *http.Response) bool {
	for _, c := range resp.Cookies() {
		if c.Name == "veld_session" && c.MaxAge < 0 && c.Value == "" && c.Path == "/" && c.HttpOnly {
			return true
		}
	}
	return false
}

// A cookie whose session ended (logout, logout-all, password change, expiry)
// is an anonymous visitor on a public route and the cookie is cleared; a
// route that needs a login still answers 401. A live cookie is left alone.
func TestEndedSessionCookieIsAnAnonymousVisitor(t *testing.T) {
	e := servertest.New(t)
	const pw, newPW = "correct horse battery", "new horse staple battery"
	keep := e.Register("stale@example.com", "stale", pw)
	other := func() string { return e.Login("stale@example.com", pw).Token }

	assertStale := func(t *testing.T, jwt string) {
		t.Helper()
		pub := withCookie(t, e, http.MethodGet, "/api/v1/orgs", jwt)
		if pub.StatusCode != http.StatusOK || !clearsSessionCookie(pub) {
			t.Fatalf("public route: status %d, cleared=%v", pub.StatusCode, clearsSessionCookie(pub))
		}
		if me := withCookie(t, e, http.MethodGet, "/api/v1/auth/me", jwt); me.StatusCode != http.StatusUnauthorized {
			t.Fatalf("login-only route: status %d, want 401", me.StatusCode)
		}
	}

	live := withCookie(t, e, http.MethodGet, "/api/v1/orgs", keep.Token)
	if live.StatusCode != http.StatusOK || len(live.Cookies()) != 0 {
		t.Fatalf("a live session was touched: status %d, cookies %v", live.StatusCode, live.Cookies())
	}

	t.Run("logout", func(t *testing.T) {
		s := other()
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/logout", s, nil, http.StatusOK)
		assertStale(t, s)
	})
	t.Run("password change", func(t *testing.T) {
		s := other()
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", keep.Token,
			map[string]string{"current_password": pw, "new_password": newPW}, http.StatusOK)
		assertStale(t, s)
	})
	t.Run("logout everywhere", func(t *testing.T) {
		kept := e.Login("stale@example.com", newPW)
		s := e.Login("stale@example.com", newPW).Token
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/logout-all", kept.Token, nil, http.StatusOK)
		assertStale(t, s)
	})
	t.Run("expired", func(t *testing.T) {
		s := e.Login("stale@example.com", newPW).Token
		if _, err := e.DB().Exec(`UPDATE sessions SET expires_at = now() - interval '1 hour'`); err != nil {
			t.Fatal(err)
		}
		assertStale(t, s)
	})
	t.Run("a bearer API token is unchanged", func(t *testing.T) {
		expectStatus(t, e, http.MethodGet, "/api/v1/orgs", "vtk_not-a-real-token", nil, http.StatusUnauthorized)
	})
}
