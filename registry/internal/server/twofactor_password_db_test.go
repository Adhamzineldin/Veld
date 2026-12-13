package server_test

import (
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// Turning two-factor on asks for the account password at the setup step: no
// password is 400, a wrong one 401, and neither creates a secret.
func TestSetupTOTPNeedsThePassword(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	s := e.Register("setpw@example.com", "setpw", replayPW)
	const path = "/api/v1/auth/setup-totp"
	expectStatus(t, e, http.MethodPost, path, s.Token, nil, http.StatusBadRequest)
	expectStatus(t, e, http.MethodPost, path, s.Token, map[string]string{"password": ""}, http.StatusBadRequest)
	expectStatus(t, e, http.MethodPost, path, s.Token, map[string]string{"password": "not the password"}, http.StatusUnauthorized)
	var pending string
	if err := e.DB().QueryRow(`SELECT pending_totp_secret FROM users WHERE id=$1`, s.UserID).Scan(&pending); err != nil || pending != "" {
		t.Fatalf("a refused setup stored a secret %q (err %v)", pending, err)
	}
	expectStatus(t, e, http.MethodPost, path, s.Token, map[string]string{"password": replayPW}, http.StatusOK)
}

// The confirm step asks for the password too, even when the setup step was
// done earlier by the same session.
func TestConfirmTOTPNeedsThePassword(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	s := e.Register("confpw@example.com", "confpw", replayPW)
	_, code := startReplacement(t, e, s)
	const path = "/api/v1/auth/confirm-totp"
	expectStatus(t, e, http.MethodPost, path, s.Token, map[string]string{"code": code}, http.StatusBadRequest)
	expectStatus(t, e, http.MethodPost, path, s.Token, map[string]string{"code": code, "password": "wrong password"}, http.StatusUnauthorized)
	if totpEnabled(t, e, s.UserID) {
		t.Fatal("2FA was enabled without the right password")
	}

	expectStatus(t, e, http.MethodPost, path, s.Token, map[string]string{"code": code, "password": replayPW}, http.StatusOK)
	if !totpEnabled(t, e, s.UserID) {
		t.Fatal("2FA not enabled with the right password")
	}
}

// Wrong passwords at the 2FA steps count in the sign-in failure bucket of the
// account: five of them lock the sign-in too.
func TestTwoFactorPasswordFailuresCountAsLoginFailures(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	s := e.Register("bucket@example.com", "bucketu", replayPW)
	for i := 0; i < 5; i++ {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/setup-totp", s.Token,
			map[string]string{"password": "wrong"}, http.StatusUnauthorized)
	}
	r, err := e.Do(http.MethodPost, "/api/v1/auth/login", "", map[string]string{"email": "bucket@example.com", "password": replayPW})
	wantLimited(t, r, err, "correct sign-in after five wrong passwords at setup-totp")
}
