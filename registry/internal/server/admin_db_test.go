package server_test

import (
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
