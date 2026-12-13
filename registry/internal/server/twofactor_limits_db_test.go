package server_test

import (
	"net/http"
	"sync"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

func fiveWrong(t *testing.T, e *servertest.Env, method, path, token string, body map[string]string) {
	t.Helper()
	for i := 0; i < 5; i++ {
		expectStatus(t, e, method, path, token, body, http.StatusUnauthorized)
	}
}

// Wrong codes at confirm-totp (first enrolment) lock the account's 2FA after
// five failures, with a Retry-After, and the right code is then refused too.
func TestConfirmTOTPFailuresLockTheAccount(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	s := e.Register("conf429@example.com", "conf429", replayPW)
	_, right := startReplacement(t, e, s)
	wrong := "000000"
	if right == wrong {
		wrong = "111111"
	}
	fiveWrong(t, e, http.MethodPost, "/api/v1/auth/confirm-totp", s.Token, map[string]string{"code": wrong, "password": replayPW})
	r, err := e.Do(http.MethodPost, "/api/v1/auth/confirm-totp", s.Token, map[string]string{"code": right, "password": replayPW})
	wantLimited(t, r, err, "correct code after five wrong confirmations")
}

// The same lock applies to a replacement (wrong current codes) and to turning
// 2FA off.
func TestReplaceAndDisableFailuresLockTheAccount(t *testing.T) {
	t.Run("replace", func(t *testing.T) {
		e := servertest.NewWithLimits(t, ratelimit.Limits{})
		s, _, c0, _ := twoFactorAccount(t, e, "rep429")
		_, fresh := startReplacement(t, e, s)
		fiveWrong(t, e, http.MethodPost, "/api/v1/auth/confirm-totp", s.Token,
			map[string]string{"code": fresh, "password": replayPW, "current_code": "000000"})
		r, err := e.Do(http.MethodPost, "/api/v1/auth/confirm-totp", s.Token,
			map[string]string{"code": fresh, "password": replayPW, "current_code": c0})
		wantLimited(t, r, err, "correct current code after five wrong ones")
	})
	t.Run("disable", func(t *testing.T) {
		e := servertest.NewWithLimits(t, ratelimit.Limits{})
		s, _, c0, _ := twoFactorAccount(t, e, "dis429")
		fiveWrong(t, e, http.MethodDelete, "/api/v1/auth/totp", s.Token,
			map[string]string{"password": replayPW, "current_code": "000000"})
		r, err := e.Do(http.MethodDelete, "/api/v1/auth/totp", s.Token,
			map[string]string{"password": replayPW, "current_code": c0})
		wantLimited(t, r, err, "correct code after five wrong ones")
		if !totpEnabled(t, e, s.UserID) {
			t.Fatal("2FA went off while the account was locked")
		}
	})
}

// clock is a test clock the server reads through Config.Now.
type clock struct {
	mu sync.Mutex
	t  time.Time
}

func (c *clock) now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.t
}

func (c *clock) advance(d time.Duration) {
	c.mu.Lock()
	c.t = c.t.Add(d)
	c.mu.Unlock()
}

// The 2FA lock lifts when its window has passed, over HTTP, without waiting.
func TestTwoFactorLockLiftsAfterTheWindow(t *testing.T) {
	e := servertest.Database(t)
	clk := &clock{t: time.Now()}
	e.StartWith(func(c *server.Config) {
		c.RateLimits = ratelimit.Limits{}
		c.Now = clk.now
	})
	_, _, c0, _ := twoFactorAccount(t, e, "lift")
	partial := partialLogin(t, e, "lift@example.com", replayPW)
	bad := map[string]string{"partial": partial, "code": "000000"}
	fiveWrong(t, e, http.MethodPost, "/api/v1/auth/totp-login", "", bad)
	r, err := e.Do(http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{"partial": partial, "code": c0})
	wantLimited(t, r, err, "right code while locked")

	clk.advance(ratelimit.FailureWindow + time.Second)
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "",
		map[string]string{"partial": partial, "code": c0}, http.StatusOK)
}
