package server_test

import (
	"net/http"
	"testing"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// meStatus asks the API who the bearer JWT belongs to and returns the status.
func meStatus(t *testing.T, e *servertest.Env, jwt string) int {
	t.Helper()
	r, err := e.Do(http.MethodGet, "/api/v1/auth/me", jwt, nil)
	if err != nil {
		t.Fatal(err)
	}
	return r.Status
}

func TestLoginCreatesARecordedSession(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("sess@example.com", "sessuser", "correct horse battery")
	e.Login("sess@example.com", "correct horse battery")

	var n int
	if err := e.DB().QueryRow(`SELECT count(*) FROM sessions WHERE user_id=$1 AND revoked_at IS NULL`, s.UserID).Scan(&n); err != nil {
		t.Fatal(err)
	}
	if n != 2 {
		t.Fatalf("live sessions = %d, want 2 (register and login)", n)
	}
}

func TestLogoutEndsTheSessionOnTheServer(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("logout@example.com", "logoutuser", "correct horse battery")
	if got := meStatus(t, e, s.Token); got != http.StatusOK {
		t.Fatalf("before logout: status %d, want 200", got)
	}
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/logout", s.Token, nil, http.StatusOK)
	if got := meStatus(t, e, s.Token); got != http.StatusUnauthorized {
		t.Fatalf("after logout the old JWT still works: status %d, want 401", got)
	}
}

func TestExpiredSessionIsRefused(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("expired@example.com", "expireduser", "correct horse battery")
	if _, err := e.DB().Exec(`UPDATE sessions SET expires_at = NOW() - interval '1 minute' WHERE user_id=$1`, s.UserID); err != nil {
		t.Fatal(err)
	}
	if got := meStatus(t, e, s.Token); got != http.StatusUnauthorized {
		t.Fatalf("expired session: status %d, want 401", got)
	}
}

func TestJWTWithoutSessionIsRefused(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("nosid@example.com", "nosiduser", "correct horse battery")
	// A token from before sessions existed: a valid session JWT with no session ID.
	old, err := serverauth.IssueJWT(s.UserID, "", serverauth.PurposeSession, servertest.JWTSecret, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	if got := meStatus(t, e, old); got != http.StatusUnauthorized {
		t.Fatalf("JWT without a session ID: status %d, want 401", got)
	}
}

func TestAPITokenIsUnaffectedByLogout(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("apitok@example.com", "apitokuser", "correct horse battery")
	plain, _ := e.CreateAPIToken(s.Token, map[string]any{"name": "ci", "scopes": []string{"read"}})
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/logout", s.Token, nil, http.StatusOK)
	if got := meStatus(t, e, plain); got != http.StatusOK {
		t.Fatalf("API token after logout: status %d, want 200", got)
	}
}

// mustStatus sends one request and fails the test unless it gets want.
func mustStatus(t *testing.T, e *servertest.Env, method, path, token string, body any, want int) {
	t.Helper()
	r, err := e.Do(method, path, token, body)
	if err != nil {
		t.Fatal(err)
	}
	if r.Status != want {
		t.Fatalf("%s %s: status %d, want %d: %s", method, path, r.Status, want, r.Body)
	}
}
