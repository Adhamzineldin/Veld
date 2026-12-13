package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// createOrgFrom creates an organization with an X-Forwarded-For header set.
func createOrgFrom(t *testing.T, e *servertest.Env, token, name, forwarded string) {
	t.Helper()
	req, err := http.NewRequest(http.MethodPost, e.URL+"/api/v1/orgs", strings.NewReader(`{"name":"`+name+`"}`))
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Authorization", "Bearer "+token)
	req.Header.Set("X-Forwarded-For", forwarded)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusCreated {
		t.Fatalf("create org %s: status %d", name, resp.StatusCode)
	}
}

func auditIP(t *testing.T, e *servertest.Env, action string) string {
	t.Helper()
	var ip string
	if err := e.DB().QueryRow(`SELECT ip FROM audit_events WHERE action = $1 ORDER BY id DESC LIMIT 1`, action).Scan(&ip); err != nil {
		t.Fatalf("read audit ip of %s: %v", action, err)
	}
	return ip
}

// Behind a trusted proxy the audit row holds the client address from
// X-Forwarded-For, the same address the rate limits use, not the proxy's.
func TestAuditRowHasTheForwardedClientBehindATrustedProxy(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) { c.TrustedProxies = []string{"127.0.0.1", "::1"} })
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	createOrgFrom(t, e, owner.Token, "acme", "203.0.113.9")
	if got := auditIP(t, e, "org.create"); got != "203.0.113.9" {
		t.Fatalf("audit ip = %q, want the forwarded client 203.0.113.9", got)
	}
}

// Without a trusted proxy the header is ignored: a client cannot choose the
// address that is written to the audit log.
func TestAuditRowIgnoresForwardedForFromAnUntrustedPeer(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	createOrgFrom(t, e, owner.Token, "acme", "203.0.113.9")
	if got := auditIP(t, e, "org.create"); got == "203.0.113.9" || got == "" {
		t.Fatalf("audit ip = %q: a client-supplied address was recorded", got)
	}
}
