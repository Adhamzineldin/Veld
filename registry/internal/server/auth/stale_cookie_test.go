package auth

import (
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// brokenStore fails every session lookup, like a database outage.
type brokenStore struct{ fakeStore }

func (brokenStore) SessionActive(string, string, time.Time) (bool, error) {
	return false, errors.New("database is down")
}

// serve calls a handler that records whether it saw a user.
func serve(a *Authenticator, req Requirement, r *http.Request) (*httptest.ResponseRecorder, *models.User) {
	var seen *models.User
	h := a.Require(req)(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		seen = GetUser(r)
		w.WriteHeader(http.StatusOK)
	}))
	w := httptest.NewRecorder()
	h.ServeHTTP(w, r)
	return w, seen
}

func cookieRequest(value string) *http.Request {
	r := httptest.NewRequest(http.MethodGet, "/", nil)
	r.AddCookie(&http.Cookie{Name: SessionCookie, Value: value})
	return r
}

func clearedCookie(t *testing.T, w *httptest.ResponseRecorder) *http.Cookie {
	t.Helper()
	for _, c := range w.Result().Cookies() {
		if c.Name == SessionCookie {
			return c
		}
	}
	return nil
}

func TestStaleSessionCookieIsAnAnonymousVisitorOnOptionalRoutes(t *testing.T) {
	f := newFixture(t)
	public := Requirement{Optional: true}
	expired, err := IssueJWT("u1", "s1", PurposeSession, testSecret, -time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	revoked, err := IssueJWT("u1", "s-revoked", PurposeSession, testSecret, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	gone, err := IssueJWT("u-gone", "s-gone", PurposeSession, testSecret, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	f.authn.store.(*fakeStore).sessions["s-gone"] = "u-gone"
	for name, value := range map[string]string{
		"expired": expired, "revoked": revoked, "user deleted": gone, "garbage": "not-a-jwt", "wrong purpose": f.secondFactor,
	} {
		t.Run(name, func(t *testing.T) {
			w, user := serve(f.authn, public, cookieRequest(value))
			if w.Code != http.StatusOK || user != nil {
				t.Fatalf("status %d, user %v: want 200 and anonymous", w.Code, user)
			}
			c := clearedCookie(t, w)
			if c == nil || c.MaxAge >= 0 || c.Value != "" || c.Path != "/" || !c.HttpOnly || c.SameSite != http.SameSiteLaxMode {
				t.Fatalf("the stale cookie was not cleared with the logout attributes: %+v", c)
			}
		})
	}
}

func TestStaleCookieClearingIsSecureOverHTTPS(t *testing.T) {
	f := newFixture(t)
	f.authn.BaseURL = "https://registry.example.com"
	w, _ := serve(f.authn, Requirement{Optional: true}, cookieRequest("not-a-jwt"))
	if c := clearedCookie(t, w); c == nil || !c.Secure {
		t.Fatalf("cookie not Secure: %+v", c)
	}
}

func TestStaleCookieStillFailsWhereALoginIsNeeded(t *testing.T) {
	f := newFixture(t)
	w, _ := serve(f.authn, Requirement{}, cookieRequest("not-a-jwt"))
	if w.Code != http.StatusUnauthorized {
		t.Fatalf("status %d, want 401", w.Code)
	}
}

func TestOnlyASessionCookieIsForgiven(t *testing.T) {
	f := newFixture(t)
	public := Requirement{Optional: true}
	t.Run("bearer header with a bad session stays 401", func(t *testing.T) {
		r := httptest.NewRequest(http.MethodGet, "/", nil)
		r.Header.Set("Authorization", "Bearer not-a-jwt")
		w, _ := serve(f.authn, public, r)
		if w.Code != http.StatusUnauthorized || clearedCookie(t, w) != nil {
			t.Fatalf("status %d", w.Code)
		}
	})
	t.Run("an API token in the cookie stays 401", func(t *testing.T) {
		w, _ := serve(f.authn, public, cookieRequest("vtk_not-a-real-token"))
		if w.Code != http.StatusUnauthorized || clearedCookie(t, w) != nil {
			t.Fatalf("status %d", w.Code)
		}
	})
	t.Run("a header token wins over a stale cookie", func(t *testing.T) {
		r := cookieRequest("not-a-jwt")
		r.Header.Set("Authorization", "Bearer "+f.adminTok)
		w, user := serve(f.authn, public, r)
		if w.Code != http.StatusOK || user == nil || clearedCookie(t, w) != nil {
			t.Fatalf("status %d, user %v", w.Code, user)
		}
	})
	t.Run("a database error never clears the cookie", func(t *testing.T) {
		a := NewAuthenticator(&brokenStore{}, testSecret)
		w, _ := serve(a, public, cookieRequest(f.session))
		if w.Code != http.StatusUnauthorized || clearedCookie(t, w) != nil {
			t.Fatalf("status %d, cookie %v", w.Code, clearedCookie(t, w))
		}
	})
	t.Run("a live session is untouched", func(t *testing.T) {
		w, user := serve(f.authn, public, cookieRequest(f.session))
		if w.Code != http.StatusOK || user == nil || clearedCookie(t, w) != nil {
			t.Fatalf("status %d", w.Code)
		}
	})
}
