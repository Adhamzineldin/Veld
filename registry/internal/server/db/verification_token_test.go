package db

import (
	"testing"
	"time"
)

// Migration 0202 removes the clear-text tokens that older versions stored:
// they are secrets and cannot be matched against hashes.
func TestMigrationRemovesClearVerificationTokens(t *testing.T) {
	dsn := migrateTestDSN(t)
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("migrate: %v", err)
	}
	_ = d.Close()
	c := inspectDB(t, dsn)
	if _, err := c.Exec(`INSERT INTO users(id,email,username,password_hash) VALUES('u1','u1@example.com','u1','x')`); err != nil {
		t.Fatal(err)
	}
	if _, err := c.Exec(`INSERT INTO email_verification_tokens(token,user_id,expires_at) VALUES('clear-old-token','u1',NOW()+interval '1 day')`); err != nil {
		t.Fatal(err)
	}
	if _, err := c.Exec(`DELETE FROM schema_migrations WHERE version=202`); err != nil {
		t.Fatal(err)
	}
	d, err = openEmbedded(dsn)
	if err != nil {
		t.Fatalf("migrate again: %v", err)
	}
	_ = d.Close()
	var n int
	if err := c.QueryRow(`SELECT count(*) FROM email_verification_tokens`).Scan(&n); err != nil || n != 0 {
		t.Fatalf("tokens after 0202 = %d (%v), want 0", n, err)
	}
}

// The database keeps a hash of the token and finds it by the emailed value.
func TestVerificationTokenRoundTripStoresAHash(t *testing.T) {
	dsn := migrateTestDSN(t)
	d, err := openEmbedded(dsn)
	if err != nil {
		t.Fatalf("migrate: %v", err)
	}
	defer d.Close()
	c := inspectDB(t, dsn)
	if _, err := c.Exec(`INSERT INTO users(id,email,username,password_hash) VALUES('u2','u2@example.com','u2','x')`); err != nil {
		t.Fatal(err)
	}
	const token = "0123456789abcdef"
	exp := time.Now().Add(time.Hour).Truncate(time.Microsecond)
	if err := d.CreateEmailVerificationToken(token, "u2", exp); err != nil {
		t.Fatal(err)
	}
	var stored string
	if err := c.QueryRow(`SELECT token FROM email_verification_tokens`).Scan(&stored); err != nil {
		t.Fatal(err)
	}
	if stored == token || stored != hashVerificationToken(token) {
		t.Fatalf("stored %q, want the hash of the token", stored)
	}
	if uid, _, err := d.GetEmailVerificationToken(token); err != nil || uid != "u2" {
		t.Fatalf("lookup by the emailed value = %q, %v; want u2", uid, err)
	}
	if uid, _, _ := d.GetEmailVerificationToken(stored); uid != "" {
		t.Fatal("the stored hash works as a token")
	}
	if err := d.DeleteEmailVerificationToken(token); err != nil {
		t.Fatal(err)
	}
	var n int
	if err := c.QueryRow(`SELECT count(*) FROM email_verification_tokens`).Scan(&n); err != nil || n != 0 {
		t.Fatalf("rows after delete = %d (%v)", n, err)
	}
}
