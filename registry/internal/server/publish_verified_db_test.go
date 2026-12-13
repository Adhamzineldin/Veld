package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// The flow the Rust end-to-end test runs: register, create an org, create a
// read+write token, publish. With no SMTP configured nothing about it changes.
func TestPublishSequenceWithoutEmailNeedsNoVerification(t *testing.T) {
	e := servertest.New(t)
	user := e.Register("e2e@example.com", "e2e", "correct horse battery")
	e.CreateOrg(user, "acme")
	token, _ := e.CreateAPIToken(user.Token, map[string]any{"name": "ci", "scopes": []string{"read", "write"}})
	e.PublishOK(servertest.Session{Token: token, UserID: user.UserID}, "acme", "lib", "1.0.0")
}

// With SMTP configured, an unverified user cannot publish; once the address is
// verified the same publish is accepted.
func TestPublishNeedsVerifiedEmailWhenEmailIsConfigured(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		// Nothing listens on this port: the verification mail fails in the background.
		c.Email = email.Config{Host: "127.0.0.1", Port: 1, From: "Veld <noreply@example.com>"}
	})
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	data := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")

	r, err := e.Publish(owner, "acme", "lib", "1.0.0", data)
	if err != nil {
		t.Fatal(err)
	}
	if r.Status != http.StatusForbidden || !strings.Contains(string(r.Body), "verify your email before publishing") {
		t.Fatalf("unverified publish: status %d body %s", r.Status, r.Body)
	}

	if _, err := e.DB().Exec(`UPDATE users SET email_verified=true WHERE username='owner'`); err != nil {
		t.Fatal(err)
	}
	e.PublishOK(owner, "acme", "lib", "1.0.0")
}
