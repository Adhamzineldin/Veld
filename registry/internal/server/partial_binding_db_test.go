package server_test

import (
	"net/http"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// A pending second-factor token ends when the password changes or the account
// signs out everywhere: it cannot finish a sign-in that the old credentials
// started.
func TestPendingTwoFactorTokenDiesWithPasswordChangeAndLogoutAll(t *testing.T) {
	const fresh = "new horse staple battery"
	t.Run("password change", func(t *testing.T) {
		e := servertest.New(t)
		s, _, c0, c1 := twoFactorAccount(t, e, "pcpart")
		partial := partialLogin(t, e, "pcpart@example.com", replayPW)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, map[string]string{
			"current_password": replayPW, "new_password": fresh, "current_code": c0,
		}, http.StatusOK)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "",
			map[string]string{"partial": partial, "code": c1}, http.StatusUnauthorized)
	})
	t.Run("logout everywhere", func(t *testing.T) {
		e := servertest.New(t)
		s, _, _, c1 := twoFactorAccount(t, e, "lopart")
		partial := partialLogin(t, e, "lopart@example.com", replayPW)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/logout-all", s.Token, nil, http.StatusOK)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "",
			map[string]string{"partial": partial, "code": c1}, http.StatusUnauthorized)
	})
	t.Run("a token issued afterwards works", func(t *testing.T) {
		e := servertest.New(t)
		s, _, _, c1 := twoFactorAccount(t, e, "okpart")
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/logout-all", s.Token, nil, http.StatusOK)
		time.Sleep(1100 * time.Millisecond) // JWT times are whole seconds
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "",
			map[string]string{"partial": partialLogin(t, e, "okpart@example.com", replayPW), "code": c1}, http.StatusOK)
	})
}
