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
