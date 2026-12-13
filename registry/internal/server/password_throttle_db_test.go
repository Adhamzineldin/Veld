package server_test

import (
	"net/http"
	"testing"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// The change-password endpoint counts wrong current passwords under the same
// per-account rule as login: once the account has used up its failures, the
// endpoint and the login both answer 429 with Retry-After, even for the right
// password, and the password is not changed.
func TestChangePasswordIsThrottledLikeLogin(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{LoginFailures: 3})
	const pw = "correct horse battery"
	s := e.Register("thr@example.com", "thr", pw)
	bad := map[string]string{"current_password": "wrong password", "new_password": "new horse staple battery"}
	for i := 0; i < 3; i++ {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, bad, http.StatusUnauthorized)
	}
	r, err := e.Do(http.MethodPost, "/api/v1/auth/change-password", s.Token,
		map[string]string{"current_password": pw, "new_password": "new horse staple battery"})
	if err != nil || r.Status != http.StatusTooManyRequests {
		t.Fatalf("after the failures: status %d, err %v; want 429", r.Status, err)
	}
	if r.Header.Get("Retry-After") == "" {
		t.Fatal("429 without Retry-After")
	}
	// The failures are the account's, not the endpoint's: login is locked too.
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/login", "", map[string]string{"email": "thr@example.com", "password": pw}, http.StatusTooManyRequests)
}

// Wrong authenticator codes sent to change-password count under the 2FA rule,
// so a stolen session cannot guess the code without limit.
func TestChangePasswordCodeGuessesAreThrottled(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{TwoFactorFailures: 3})
	const pw = "correct horse battery"
	s := e.Register("code@example.com", "coder", pw)
	secret, err := serverauth.GenerateTOTPSecret()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE users SET totp_enabled=true, totp_secret=$1 WHERE id=$2`, secret, s.UserID); err != nil {
		t.Fatal(err)
	}
	body := map[string]string{"current_password": pw, "new_password": "new horse staple battery", "current_code": "000000"}
	for i := 0; i < 3; i++ {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, body, http.StatusUnauthorized)
	}
	code, err := serverauth.CurrentTOTP(secret)
	if err != nil {
		t.Fatal(err)
	}
	body["current_code"] = code
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, body, http.StatusTooManyRequests)
}
