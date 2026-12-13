package server_test

import (
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

func TestCreateAccountStoresOnceAndRefusesDuplicates(t *testing.T) {
	e := servertest.Database(t)
	srv, err := server.New(server.Config{DSN: e.DSN(), StoragePath: t.TempDir(), JWTSecret: servertest.JWTSecret})
	if err != nil {
		t.Fatalf("start registry: %v", err)
	}
	srv.Close() // the operator command opens its own connection

	u, err := server.CreateAccount(e.DSN(), "Ops@Example.com", "Ops", "correct horse")
	if err != nil {
		t.Fatalf("CreateAccount: %v", err)
	}
	if u.Username != "ops" || u.Email != "ops@example.com" {
		t.Fatalf("stored as %q / %q, want normalised values", u.Username, u.Email)
	}
	if _, err := server.CreateAccount(e.DSN(), "ops@example.com", "other", "correct horse"); err == nil {
		t.Fatal("a second account with the same email was accepted")
	}
	if _, err := server.CreateAccount(e.DSN(), "other@example.com", "OPS", "correct horse"); err == nil {
		t.Fatal("a second account with the same username was accepted")
	}
	if _, err := server.CreateAccount(e.DSN(), "bad", "ops2", "correct horse"); err == nil {
		t.Fatal("an invalid email was accepted")
	}
}

// An account made by the operator is verified: there is no mailbox to confirm,
// and a registry with email would otherwise refuse the account's first publish.
func TestCreateAccountMakesAVerifiedUserWhoCanLogIn(t *testing.T) {
	e := servertest.New(t)
	u, err := server.CreateAccount(e.DSN(), "ops@example.com", "ops", "correct horse")
	if err != nil {
		t.Fatalf("CreateAccount: %v", err)
	}
	if !u.EmailVerified {
		t.Fatal("the returned account is not marked verified")
	}
	var verified bool
	if err := e.DB().QueryRow(`SELECT email_verified FROM users WHERE id=$1`, u.ID).Scan(&verified); err != nil {
		t.Fatal(err)
	}
	if !verified {
		t.Fatal("the stored account has email_verified = false")
	}
	e.Login("ops@example.com", "correct horse")
}

// Self-service registration still creates an unverified account.
func TestRegisteredAccountStaysUnverifiedUntilConfirmed(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("self@example.com", "self", "correct horse")
	var verified bool
	if err := e.DB().QueryRow(`SELECT email_verified FROM users WHERE email=$1`, "self@example.com").Scan(&verified); err != nil {
		t.Fatal(err)
	}
	if verified {
		t.Fatalf("a self-registered account is verified at once: %v", s)
	}
}

// An operator-created account is audited with no actor and no org, named by
// its username. The row never holds the email address or the password, and a
// refused duplicate records nothing.
func TestCreateAccountIsAudited(t *testing.T) {
	e := servertest.New(t)
	u, err := server.CreateAccount(e.DSN(), "ops@example.com", "ops", "correct horse")
	if err != nil {
		t.Fatalf("CreateAccount: %v", err)
	}
	if _, err := server.CreateAccount(e.DSN(), "ops@example.com", "ops2", "correct horse"); err == nil {
		t.Fatal("duplicate email was accepted")
	}
	rows, err := e.DB().Query(`SELECT actor_id, org_id IS NULL, target, ip, detail::text FROM audit_events WHERE action='user.create'`)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	n := 0
	for rows.Next() {
		var actor, target, ip, detail string
		var orgNull bool
		if err := rows.Scan(&actor, &orgNull, &target, &ip, &detail); err != nil {
			t.Fatal(err)
		}
		n++
		if actor != "" || !orgNull || target != "ops" || ip != "" {
			t.Fatalf("row = actor %q, org null %v, target %q, ip %q", actor, orgNull, target, ip)
		}
		if !strings.Contains(detail, u.ID) || strings.Contains(detail, "ops@example.com") || strings.Contains(detail, "correct horse") {
			t.Fatalf("detail = %s", detail)
		}
	}
	if n != 1 {
		t.Fatalf("%d user.create rows, want 1", n)
	}
}
