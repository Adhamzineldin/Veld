package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// With registration closed the API refuses sign-up, and the operator command
// is the way to make the first account: that account can log in.
func TestFirstAccountComesFromTheOperatorWhenRegistrationIsClosed(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		c.Registration = handlers.Registration{Mode: handlers.RegistrationClosed}
	})
	r, err := e.Do(http.MethodPost, "/api/v1/auth/register", "", map[string]string{
		"email": "anyone@example.com", "username": "anyone", "password": "correct horse",
	})
	if err != nil || r.Status != http.StatusForbidden {
		t.Fatalf("closed registration: status %d, err %v; want 403", r.Status, err)
	}
	if _, err := server.CreateAccount(e.DSN(), "first@example.com", "first", "correct horse"); err != nil {
		t.Fatalf("CreateAccount while registration is closed: %v", err)
	}
	e.Login("first@example.com", "correct horse")
}

// The probes are not the web UI, need no credential (even a wrong one is
// ignored) and are never rate limited, however hard the limits are hit.
func TestProbesNeedNoCredentialAndAreNotRateLimited(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		c.RateLimits = ratelimit.Limits{LoginPerIP: 1, RegisterPerIP: 1, LoginFailures: 1, PublishPerToken: 1, TokensPerAccount: 1, TwoFactorFailures: 1}
	})
	login := map[string]string{"email": "nobody@example.com", "password": "wrong password"}
	var limited bool
	for i := 0; i < 5 && !limited; i++ {
		r, err := e.Do(http.MethodPost, "/api/v1/auth/login", "", login)
		limited = err == nil && r.Status == http.StatusTooManyRequests
	}
	if !limited {
		t.Fatal("the login limit was never reached, so this test proves nothing")
	}
	for _, path := range []string{"/healthz", "/readyz"} {
		for _, token := range []string{"", "vtk_not_a_real_token"} {
			for i := 0; i < 20; i++ {
				r, err := e.Do(http.MethodGet, path, token, nil)
				if err != nil || r.Status != http.StatusOK {
					t.Fatalf("GET %s (token %q, try %d): status %d, err %v; want 200", path, token, i, r.Status, err)
				}
				if strings.Contains(string(r.Body), "<html") || !strings.HasPrefix(string(r.Body), `{"status":`) {
					t.Fatalf("GET %s served %q, not a probe answer", path, r.Body)
				}
			}
		}
	}
}

// Only GET is a probe. Another method on a probe path is refused and never
// served the web UI.
func TestProbePathsRefuseOtherMethods(t *testing.T) {
	e := servertest.New(t)
	for _, path := range []string{"/healthz", "/readyz"} {
		r, err := e.Do(http.MethodPost, path, "", nil)
		if err != nil {
			t.Fatal(err)
		}
		if r.Status != http.StatusMethodNotAllowed || strings.Contains(string(r.Body), "<html") {
			t.Fatalf("POST %s = %d %q: served something", path, r.Status, r.Body)
		}
	}
}
