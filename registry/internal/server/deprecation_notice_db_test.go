package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

type noticeFixture struct {
	e    *servertest.Env
	mail *mailbox
	acme servertest.Session // owns acme/lib, and acme/self which depends on it
	beta servertest.Session // owns beta/app, which depends on acme/lib ^1.0
	gam  servertest.Session // owns gamma/app, which depends on acme/lib ^2.0
}

func (f noticeFixture) verify(t *testing.T, usernames ...string) {
	t.Helper()
	for _, u := range usernames {
		if _, err := f.e.DB().Exec(`UPDATE users SET email_verified = true WHERE username = $1`, u); err != nil {
			t.Fatal(err)
		}
	}
}

func dependsOnLibRange(r string) string {
	return "\n[dependencies]\n\"@acme/lib\" = \"" + r + "\"\n"
}

// newNoticeFixture starts a registry with e-mail configured and publishes acme/lib
// 1.0.0, 1.1.0 and 2.0.0 plus one dependent package in each of three organizations.
func newNoticeFixture(t *testing.T) noticeFixture {
	t.Helper()
	mail := startCapturingSMTP(t)
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		c.Email = email.Config{Host: mail.Host, Port: mail.Port, From: "Veld <noreply@veld.test>"}
	})
	f := noticeFixture{e: e, mail: mail,
		acme: e.Register("acme-owner@example.com", "acmeowner", "correct horse battery"),
		beta: e.Register("beta-owner@example.com", "betaowner", "correct horse battery"),
		gam:  e.Register("gamma-owner@example.com", "gammaowner", "correct horse battery"),
	}
	f.verify(t, "acmeowner", "betaowner", "gammaowner")
	e.CreateOrg(f.acme, "acme")
	e.CreateOrg(f.beta, "beta")
	e.CreateOrg(f.gam, "gamma")
	for _, v := range []string{"1.0.0", "1.1.0", "2.0.0"} {
		e.PublishOK(f.acme, "acme", "lib", v)
	}
	publishDependent(t, e, f.acme, "acme", "self", "^1.0")
	publishDependent(t, e, f.beta, "beta", "app", "^1.0")
	publishDependent(t, e, f.gam, "gamma", "app", "^2.0")
	return f
}

func publishDependent(t *testing.T, e *servertest.Env, s servertest.Session, org, name, rng string) {
	t.Helper()
	data := servertest.TarballWithManifest(t, org, name, "1.0.0", "model A { id: string }\n", dependsOnLibRange(rng))
	r, err := e.Publish(s, org, name, "1.0.0", data)
	mustStatus(t, r, err, http.StatusCreated, "publish "+org+"/"+name)
}

// A range deprecation mails the owner of each other organization with a
// dependent that the range reaches: once, never the deprecating organization,
// never an organization whose dependency range the deprecation does not touch.
// Sending the same deprecation again mails nobody; a new message is a new one.
func TestRangeDeprecationMailsDependentOwnersOnce(t *testing.T) {
	f := newNoticeFixture(t)
	body := map[string]string{"range": "<2.0.0", "message": "use <b>2.x</b> instead", "sunset": "2027-06-01T00:00:00Z"}
	expectStatus(t, f.e, http.MethodPost, "/api/v1/packages/acme/lib/deprecate", f.acme.Token, body, http.StatusOK)

	got := f.mail.waitFor(t, "deprecated", 1)
	settle()
	got = f.mail.with("deprecated")
	if len(got) != 1 {
		t.Fatalf("%d deprecation mails, want 1: %+v", len(got), got)
	}
	m := got[0]
	if m.To != "beta-owner@example.com" {
		t.Fatalf("mail went to %q, want the owner of beta", m.To)
	}
	for _, want := range []string{"@acme/lib", "1.0.0", "1.1.0", "@beta/app@1.0.0", "2027-06-01", "&lt;b&gt;2.x&lt;/b&gt;"} {
		if !strings.Contains(m.Body, want) {
			t.Errorf("mail body lacks %q:\n%s", want, m.Body)
		}
	}
	if strings.Contains(m.Body, "<b>2.x</b>") {
		t.Error("the deprecation message reached the mail unescaped")
	}

	expectStatus(t, f.e, http.MethodPost, "/api/v1/packages/acme/lib/deprecate", f.acme.Token, body, http.StatusOK)
	settle()
	if n := len(f.mail.with("deprecated")); n != 1 {
		t.Fatalf("the same deprecation sent again produced %d mails in all, want 1", n)
	}

	body["message"] = "really, move to 2.x"
	expectStatus(t, f.e, http.MethodPost, "/api/v1/packages/acme/lib/deprecate", f.acme.Token, body, http.StatusOK)
	f.mail.waitFor(t, "deprecated", 2)
}

// The one-version route mails the dependents' owners the same way, and clearing
// a deprecation mails nobody.
func TestSingleVersionDeprecationMailsDependentOwners(t *testing.T) {
	f := newNoticeFixture(t)
	expectStatus(t, f.e, http.MethodPost, "/api/v1/packages/acme/lib/2.0.0/deprecate", f.acme.Token, map[string]string{"message": "retired"}, http.StatusOK)
	got := f.mail.waitFor(t, "deprecated", 1)
	if got[0].To != "gamma-owner@example.com" || !strings.Contains(got[0].Subject, "2.0.0") {
		t.Fatalf("mail = %+v, want the owner of gamma told about 2.0.0", got[0])
	}
	expectStatus(t, f.e, http.MethodPost, "/api/v1/packages/acme/lib/2.0.0/deprecate", f.acme.Token, map[string]string{"message": ""}, http.StatusOK)
	settle()
	if n := len(f.mail.with("deprecated")); n != 1 {
		t.Fatalf("%d mails after clearing, want 1", n)
	}
}

// Only owners with a verified address are mailed, and a person who owns two
// affected organizations gets one mail for the deprecation.
func TestDeprecationMailSkipsUnverifiedOwnersAndMergesOrganizations(t *testing.T) {
	f := newNoticeFixture(t)
	// betaowner also owns a second organization with a dependent.
	f.e.CreateOrg(f.beta, "beta2")
	publishDependent(t, f.e, f.beta, "beta2", "tool", "^1.0")
	// gammaowner is unverified: not mailed even though gamma depends on 2.0.0.
	if _, err := f.e.DB().Exec(`UPDATE users SET email_verified = false WHERE username = 'gammaowner'`); err != nil {
		t.Fatal(err)
	}
	expectStatus(t, f.e, http.MethodPost, "/api/v1/packages/acme/lib/deprecate", f.acme.Token,
		map[string]string{"range": "*", "message": "gone"}, http.StatusOK)
	f.mail.waitFor(t, "deprecated", 1)
	settle()
	got := f.mail.with("deprecated")
	if len(got) != 1 || got[0].To != "beta-owner@example.com" {
		t.Fatalf("mails = %+v, want exactly one, to the owner of beta and beta2", got)
	}
	for _, want := range []string{"@beta/app@1.0.0", "@beta2/tool@1.0.0"} {
		if !strings.Contains(got[0].Body, want) {
			t.Errorf("merged mail lacks %q", want)
		}
	}
}

// With e-mail not configured a deprecation sends nothing and records no notice.
func TestDeprecationMailsNothingWithoutEmail(t *testing.T) {
	e := servertest.New(t)
	acme := e.Register("acme-owner@example.com", "acmeowner", "correct horse battery")
	beta := e.Register("beta-owner@example.com", "betaowner", "correct horse battery")
	if _, err := e.DB().Exec(`UPDATE users SET email_verified = true`); err != nil {
		t.Fatal(err)
	}
	e.CreateOrg(acme, "acme")
	e.CreateOrg(beta, "beta")
	e.PublishOK(acme, "acme", "lib", "1.0.0")
	publishDependent(t, e, beta, "beta", "app", "^1.0")
	expectStatus(t, e, http.MethodPost, "/api/v1/packages/acme/lib/deprecate", acme.Token,
		map[string]string{"range": "*", "message": "gone"}, http.StatusOK)
	settle()
	if n := count(t, e, `SELECT count(*) FROM deprecation_notices`); n != 0 {
		t.Fatalf("%d notices recorded without e-mail configured, want 0", n)
	}
}

// A mail that cannot be sent gives its claim back, so the notice is not lost:
// the same deprecation mails the owner once the mail server is reachable.
func TestFailedDeprecationMailReleasesItsClaim(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		c.Email = email.Config{Host: "127.0.0.1", Port: 1, From: "Veld <noreply@veld.test>"}
	})
	acme := e.Register("acme-owner@example.com", "acmeowner", "correct horse battery")
	beta := e.Register("beta-owner@example.com", "betaowner", "correct horse battery")
	if _, err := e.DB().Exec(`UPDATE users SET email_verified = true`); err != nil {
		t.Fatal(err)
	}
	e.CreateOrg(acme, "acme")
	e.CreateOrg(beta, "beta")
	e.PublishOK(acme, "acme", "lib", "1.0.0")
	publishDependent(t, e, beta, "beta", "app", "^1.0")
	expectStatus(t, e, http.MethodPost, "/api/v1/packages/acme/lib/deprecate", acme.Token,
		map[string]string{"range": "*", "message": "gone"}, http.StatusOK)
	settle()
	if n := count(t, e, `SELECT count(*) FROM deprecation_notices`); n != 0 {
		t.Fatalf("%d claims left after the mail failed, want 0", n)
	}
}
