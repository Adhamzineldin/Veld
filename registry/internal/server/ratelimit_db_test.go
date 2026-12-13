package server_test

import (
	"fmt"
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// wantLimited asks for a 429 with a Retry-After header.
func wantLimited(t *testing.T, r servertest.Response, err error, what string) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
	if r.Status != http.StatusTooManyRequests {
		t.Fatalf("%s: status %d, want 429: %s", what, r.Status, r.Body)
	}
	if r.Header.Get("Retry-After") == "" {
		t.Fatalf("%s: 429 without Retry-After", what)
	}
}

func TestLoginIsLimitedPerClientAddress(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	e.Register("rate@example.com", "rateuser", "correct horse battery")
	// Ten attempts on ten different (unknown) accounts: only the per-address rule can refuse.
	for i := 0; i < 10; i++ {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/login", "", map[string]string{
			"email": fmt.Sprintf("nobody%d@example.com", i), "password": "wrong password",
		}, http.StatusUnauthorized)
	}
	r, err := e.Do(http.MethodPost, "/api/v1/auth/login", "", map[string]string{
		"email": "rate@example.com", "password": "correct horse battery",
	})
	wantLimited(t, r, err, "eleventh login from one address")
}

func TestFailedPasswordsLockTheAccount(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	e.Register("lock@example.com", "lockuser", "correct horse battery")
	for i := 0; i < 5; i++ {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/login", "", map[string]string{
			"email": "lock@example.com", "password": "wrong password",
		}, http.StatusUnauthorized)
	}
	r, err := e.Do(http.MethodPost, "/api/v1/auth/login", "", map[string]string{
		"email": "lock@example.com", "password": "correct horse battery",
	})
	wantLimited(t, r, err, "correct password after five failures")
}

func TestRegistrationIsLimitedPerClientAddress(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	for i := 0; i < 5; i++ {
		e.Register(fmt.Sprintf("reg%d@example.com", i), fmt.Sprintf("reguser%d", i), "correct horse battery")
	}
	r, err := e.Do(http.MethodPost, "/api/v1/auth/register", "", map[string]string{
		"email": "reg9@example.com", "username": "reguser9", "password": "correct horse battery",
	})
	wantLimited(t, r, err, "sixth registration from one address")
}

func TestTwoFactorFailuresLockTheAccount(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	const pw = "correct horse battery"
	s := e.Register("twofactor@example.com", "twofactor", pw)
	secret, err := auth.GenerateTOTPSecret()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE users SET totp_enabled=true, totp_secret=$1 WHERE id=$2`, secret, s.UserID); err != nil {
		t.Fatal(err)
	}
	var partial struct {
		Partial string `json:"partial"`
	}
	r := mustLogin(t, e, "twofactor@example.com", pw)
	r.JSON(t, &partial)
	for i := 0; i < 5; i++ {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
			"partial": partial.Partial, "code": "000000",
		}, http.StatusUnauthorized)
	}
	code, err := auth.CurrentTOTP(secret)
	if err != nil {
		t.Fatal(err)
	}
	r2, err := e.Do(http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
		"partial": partial.Partial, "code": code,
	})
	wantLimited(t, r2, err, "correct code after five 2FA failures")
}

// mustLogin logs in without the session helper, so the raw answer is kept.
func mustLogin(t *testing.T, e *servertest.Env, email, pw string) servertest.Response {
	t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/auth/login", "", map[string]string{"email": email, "password": pw})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("login: status %d, err %v: %s", r.Status, err, r.Body)
	}
	return r
}

func TestTokenCreationIsLimitedPerAccount(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	s := e.Register("tokens@example.com", "tokenlimit", "correct horse battery")
	for i := 0; i < 20; i++ {
		e.CreateAPIToken(s.Token, map[string]any{"name": fmt.Sprintf("t%d", i), "scopes": []string{"read"}})
	}
	r, err := e.Do(http.MethodPost, "/api/v1/tokens", s.Token, map[string]any{"name": "one more", "scopes": []string{"read"}})
	wantLimited(t, r, err, "twenty-first token in an hour")
}

func TestPublishIsLimitedPerToken(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{})
	s := e.Register("publish@example.com", "publishlimit", "correct horse battery")
	e.CreateOrg(s, "ratelimitorg")
	plain, _ := e.CreateAPIToken(s.Token, map[string]any{"name": "ci", "scopes": []string{"write"}})
	for i := 0; i < 30; i++ {
		version := fmt.Sprintf("0.0.%d", i+1)
		tarball := servertest.Tarball(t, "ratelimitorg", "pkg", version, strings.Repeat("x", 1))
		r, err := e.PostPackage(plain, "ratelimitorg", "pkg", version, tarball)
		if err != nil || r.Status != http.StatusCreated {
			t.Fatalf("publish %d: status %d, err %v: %s", i+1, r.Status, err, r.Body)
		}
	}
	tarball := servertest.Tarball(t, "ratelimitorg", "pkg", "0.0.99", "x")
	r, err := e.PostPackage(plain, "ratelimitorg", "pkg", "0.0.99", tarball)
	wantLimited(t, r, err, "thirty-first publish with one token")
}
