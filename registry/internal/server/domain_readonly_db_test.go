package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

func startDomainMode(t *testing.T) *servertest.Env {
	t.Helper()
	e := servertest.Database(t)
	mail := startCapturingSMTP(t)
	e.StartWith(func(c *server.Config) {
		c.Registration = handlers.Registration{Mode: handlers.RegistrationDomain, Domains: []string{"acme.com"}}
		c.Email = email.Config{Host: mail.Host, Port: mail.Port, From: "noreply@veld.test"}
	})
	return e
}

func expectVerifyFirst(t *testing.T, e *servertest.Env, method, path, token string, body any) {
	t.Helper()
	r, err := e.Do(method, path, token, body)
	if err != nil {
		t.Fatal(err)
	}
	if r.Status != http.StatusForbidden || !strings.Contains(string(r.Body), "verify your email") {
		t.Fatalf("%s %s: status %d body %s, want 403 asking to verify the email first", method, path, r.Status, r.Body)
	}
}

// In domain mode an account whose address is not verified can sign in and
// read, resend the verification, change its password and log out, but every
// other write answers 403 until the address is verified.
func TestDomainModeUnverifiedAccountIsReadOnly(t *testing.T) {
	e := startDomainMode(t)
	const pw, newPW = "correct horse battery", "new horse staple battery"
	s := e.Register("dev@acme.com", "dev", pw)

	t.Run("allowed", func(t *testing.T) {
		expectStatus(t, e, http.MethodGet, "/api/v1/auth/me", s.Token, nil, http.StatusOK)
		expectStatus(t, e, http.MethodGet, "/api/v1/orgs", s.Token, nil, http.StatusOK)
		expectStatus(t, e, http.MethodGet, "/api/v1/tokens", s.Token, nil, http.StatusOK)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/resend-verification", s.Token, nil, http.StatusOK)
		other := e.Login("dev@acme.com", pw)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/logout-all", other.Token, nil, http.StatusOK)
		s = e.Login("dev@acme.com", pw)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token,
			map[string]string{"current_password": pw, "new_password": newPW}, http.StatusOK)
		s = e.Login("dev@acme.com", newPW)
	})
	t.Run("refused", func(t *testing.T) {
		expectVerifyFirst(t, e, http.MethodPost, "/api/v1/orgs", s.Token, map[string]string{"name": "acme"})
		expectVerifyFirst(t, e, http.MethodPost, "/api/v1/tokens", s.Token, map[string]any{"name": "ci", "scopes": []string{"write"}})
		expectVerifyFirst(t, e, http.MethodPost, "/api/v1/auth/setup-totp", s.Token, map[string]string{"password": newPW})
		expectVerifyFirst(t, e, http.MethodPost, "/api/v1/packages", s.Token, map[string]string{})
		expectVerifyFirst(t, e, http.MethodPatch, "/api/v1/packages/acme/pkg", s.Token, map[string]string{"visibility": "public"})
		expectVerifyFirst(t, e, http.MethodPost, "/api/v1/orgs/acme/members", s.Token, map[string]string{"username": "x", "role": "member"})
		expectVerifyFirst(t, e, http.MethodPost, "/api/v1/packages/acme/pkg/1.0.0/yank", s.Token, nil)
	})
	t.Run("nothing was created", func(t *testing.T) {
		var n int
		if err := e.DB().QueryRow(`SELECT (SELECT COUNT(*) FROM orgs)+(SELECT COUNT(*) FROM tokens)`).Scan(&n); err != nil || n != 0 {
			t.Fatalf("rows created by refused writes: %d, %v", n, err)
		}
	})
	t.Run("verified accounts write", func(t *testing.T) {
		if _, err := e.DB().Exec(`UPDATE users SET email_verified=true`); err != nil {
			t.Fatal(err)
		}
		expectStatus(t, e, http.MethodPost, "/api/v1/orgs", s.Token, map[string]string{"name": "acme"}, http.StatusCreated)
	})
}

// The read-only rule covers API tokens too: a token of an account whose
// address is not (or no longer) verified cannot write.
func TestDomainModeUnverifiedAccountTokenCannotWrite(t *testing.T) {
	e := startDomainMode(t)
	s := e.Register("tok@acme.com", "tokuser", "correct horse battery")
	if _, err := e.DB().Exec(`UPDATE users SET email_verified=true`); err != nil {
		t.Fatal(err)
	}
	plain, _ := e.CreateAPIToken(s.Token, map[string]any{"name": "ci", "scopes": []string{"admin"}})
	if _, err := e.DB().Exec(`UPDATE users SET email_verified=false`); err != nil {
		t.Fatal(err)
	}
	expectStatus(t, e, http.MethodGet, "/api/v1/tokens", plain, nil, http.StatusOK)
	expectVerifyFirst(t, e, http.MethodPost, "/api/v1/orgs", plain, map[string]string{"name": "acme"})
}

// The other modes are unchanged: an unverified account still writes in open
// mode, and an account an administrator created is verified already.
func TestOpenModeUnverifiedAccountStillWrites(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("open@example.com", "openuser", "correct horse battery")
	expectStatus(t, e, http.MethodPost, "/api/v1/orgs", s.Token, map[string]string{"name": "openorg"}, http.StatusCreated)
}
