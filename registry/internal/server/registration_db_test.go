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

func register(t *testing.T, e *servertest.Env, email, username string) (int, string) {
	t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/auth/register", "", map[string]string{
		"email": email, "username": username, "password": "correct horse battery",
	})
	if err != nil {
		t.Fatal(err)
	}
	return r.Status, string(r.Body)
}

// With registration closed every attempt is refused with 403, and no account
// is created.
func TestRegistrationClosedRefusesEveryone(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		c.Registration = handlers.Registration{Mode: handlers.RegistrationClosed}
	})
	status, body := register(t, e, "dev@acme.com", "dev")
	if status != http.StatusForbidden || !strings.Contains(body, "registration is closed") {
		t.Fatalf("closed: status %d body %s", status, body)
	}
	var n int
	if err := e.DB().QueryRow(`SELECT COUNT(*) FROM users`).Scan(&n); err != nil || n != 0 {
		t.Fatalf("users after refused registration: %d, %v", n, err)
	}
}

// In domain mode only addresses at the listed domains register; the domain is
// matched without regard to case.
func TestRegistrationDomainAllowsOnlyListedDomains(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		c.Registration = handlers.Registration{Mode: handlers.RegistrationDomain, Domains: []string{"acme.com"}}
		c.Email = email.Config{Host: "127.0.0.1", Port: 1, From: "noreply@veld.test"}
	})
	if status, body := register(t, e, "dev@gmail.com", "dev"); status != http.StatusForbidden || !strings.Contains(body, "acme.com") {
		t.Fatalf("other domain: status %d body %s", status, body)
	}
	if status, body := register(t, e, "Dev@ACME.com", "dev"); status != http.StatusCreated {
		t.Fatalf("listed domain: status %d body %s", status, body)
	}
}
