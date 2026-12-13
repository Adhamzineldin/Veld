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

func TestChangePasswordEndsTheOtherSessionsOnly(t *testing.T) {
	e := servertest.New(t)
	const old, fresh = "correct horse battery", "new horse staple battery"
	here := e.Register("change@example.com", "changer", old)
	there := e.Login("change@example.com", old)
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", here.Token, map[string]string{
		"current_password": old, "new_password": fresh,
	}, http.StatusOK)

	if got := meStatus(t, e, here.Token); got != http.StatusOK {
		t.Fatalf("the session that changed the password: status %d, want 200", got)
	}
	if got := meStatus(t, e, there.Token); got != http.StatusUnauthorized {
		t.Fatalf("another session after the change: status %d, want 401", got)
	}
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/login", "", map[string]string{
		"email": "change@example.com", "password": old,
	}, http.StatusUnauthorized)
	e.Login("change@example.com", fresh)
}

func TestChangePasswordNeedsTheCurrentPassword(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("wrongcur@example.com", "wrongcur", "correct horse battery")
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, map[string]string{
		"current_password": "not the password", "new_password": "new horse staple battery",
	}, http.StatusUnauthorized)
	e.Login("wrongcur@example.com", "correct horse battery")
}

func TestChangePasswordValidatesTheNewPassword(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("short@example.com", "shortpw", "correct horse battery")
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, map[string]string{
		"current_password": "correct horse battery", "new_password": "short",
	}, http.StatusBadRequest)
}

func TestChangePasswordNeedsTheAuthenticatorCodeWhenTwoFactorIsOn(t *testing.T) {
	e := servertest.New(t)
	const pw = "correct horse battery"
	s := e.Register("twofa@example.com", "twofa", pw)
	secret, err := serverauth.GenerateTOTPSecret()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE users SET totp_enabled=true, totp_secret=$1 WHERE id=$2`, secret, s.UserID); err != nil {
		t.Fatal(err)
	}
	body := map[string]string{"current_password": pw, "new_password": "new horse staple battery"}
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, body, http.StatusUnauthorized)

	code, err := serverauth.CurrentTOTP(secret)
	if err != nil {
		t.Fatal(err)
	}
	body["current_code"] = code
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, body, http.StatusOK)
}

func TestChangePasswordRefusesAPITokens(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("tokpw@example.com", "tokpw", "correct horse battery")
	plain, _ := e.CreateAPIToken(s.Token, map[string]any{"name": "ci", "scopes": []string{"admin"}})
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", plain, map[string]string{
		"current_password": "correct horse battery", "new_password": "new horse staple battery",
	}, http.StatusForbidden)
}

func TestLogoutAllEndsEverySessionButNotAPITokens(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("all@example.com", "allsess", "correct horse battery")
	other := e.Login("all@example.com", "correct horse battery")
	plain, _ := e.CreateAPIToken(s.Token, map[string]any{"name": "ci", "scopes": []string{"read"}})
	mustStatus(t, e, http.MethodPost, "/api/v1/auth/logout-all", s.Token, nil, http.StatusOK)

	for name, tok := range map[string]string{"this session": s.Token, "the other session": other.Token} {
		if got := meStatus(t, e, tok); got != http.StatusUnauthorized {
			t.Fatalf("%s after logout-all: status %d, want 401", name, got)
		}
	}
	if got := meStatus(t, e, plain); got != http.StatusOK {
		t.Fatalf("API token after logout-all: status %d, want 200", got)
	}
}
