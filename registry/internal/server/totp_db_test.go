package server_test

import (
	"net/http"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// partialLogin logs in with a password on an account that has 2FA and returns
// the second-factor token the TOTP step needs.
func partialLogin(t *testing.T, e *servertest.Env, email, pw string) string {
	t.Helper()
	var body struct {
		Partial string `json:"partial"`
	}
	mustLogin(t, e, email, pw).JSON(t, &body)
	if body.Partial == "" {
		t.Fatal("login did not ask for a second factor")
	}
	return body.Partial
}

// TestTOTPCodeIsSpentOnce covers the replay rule: a code is accepted for one
// time step, and no code for the same or an earlier step is accepted after it.
func TestTOTPCodeIsSpentOnce(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	const email, pw = "replay@example.com", "correct horse battery"
	s := e.Register(email, "replayuser", pw)

	var setup struct {
		Secret string `json:"secret"`
	}
	r, err := e.Do(http.MethodPost, "/api/v1/auth/setup-totp", s.Token, map[string]string{"password": pw})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("setup-totp: status %d, err %v", r.Status, err)
	}
	r.JSON(t, &setup)

	now := time.Now()
	confirm, err := auth.CodeAt(setup.Secret, now)
	if err != nil {
		t.Fatal(err)
	}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/confirm-totp", s.Token, map[string]string{"code": confirm, "password": pw}, http.StatusOK)

	t.Run("the code that confirmed enrolment cannot sign in", func(t *testing.T) {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
			"partial": partialLogin(t, e, email, pw), "code": confirm,
		}, http.StatusUnauthorized)
	})

	next, err := auth.CodeAt(setup.Secret, now.Add(30*time.Second))
	if err != nil {
		t.Fatal(err)
	}
	t.Run("the next step signs in once", func(t *testing.T) {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
			"partial": partialLogin(t, e, email, pw), "code": next,
		}, http.StatusOK)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
			"partial": partialLogin(t, e, email, pw), "code": next,
		}, http.StatusUnauthorized)
	})

	t.Run("an earlier step is refused after a later one", func(t *testing.T) {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
			"partial": partialLogin(t, e, email, pw), "code": confirm,
		}, http.StatusUnauthorized)
	})
}
