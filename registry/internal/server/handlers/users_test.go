package handlers

import (
	"strings"
	"testing"
)

func TestNormalizeRegistration(t *testing.T) {
	ok := "correct horse"
	cases := []struct {
		name, email, username, password string
		wantEmail, wantUser             string
		wantErr                         bool
	}{
		{"normal", "a@example.com", "alice", ok, "a@example.com", "alice", false},
		{"case and spaces are normalised", "  A@Example.COM ", " Alice ", ok, "a@example.com", "alice", false},
		{"missing field", "", "alice", ok, "", "", true},
		{"display-name address", "Alice <a@example.com>", "alice", ok, "", "", true},
		{"not an address", "alice", "alice", ok, "", "", true},
		{"address too long", strings.Repeat("a", 250) + "@x.io", "alice", ok, "", "", true},
		{"username too short", "a@example.com", "al", ok, "", "", true},
		{"username too long", "a@example.com", strings.Repeat("a", 33), ok, "", "", true},
		{"username with html", "a@example.com", "<a href=x>", ok, "", "", true},
		{"username starting with '-'", "a@example.com", "-alice", ok, "", "", true},
		{"username with '_' and '-'", "a@example.com", "al_ice-2", ok, "a@example.com", "al_ice-2", false},
		{"password too short", "a@example.com", "alice", "short", "", "", true},
		{"password of 72 bytes", "a@example.com", "alice", strings.Repeat("p", 72), "a@example.com", "alice", false},
		{"password of 73 bytes", "a@example.com", "alice", strings.Repeat("p", 73), "", "", true},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			e, u, err := normalizeRegistration(c.email, c.username, c.password)
			if (err != nil) != c.wantErr {
				t.Fatalf("err = %v, wantErr %v", err, c.wantErr)
			}
			if !c.wantErr && (e != c.wantEmail || u != c.wantUser) {
				t.Fatalf("got (%q, %q), want (%q, %q)", e, u, c.wantEmail, c.wantUser)
			}
		})
	}
}

func TestNewAccountNormalisesAndHashes(t *testing.T) {
	u, err := NewAccount("  Admin@Example.COM ", "Admin", "correct horse")
	if err != nil {
		t.Fatalf("NewAccount: %v", err)
	}
	if u.Email != "admin@example.com" || u.Username != "admin" {
		t.Fatalf("stored as %q / %q, want lowercase trimmed values", u.Email, u.Username)
	}
	if u.PasswordHash == "" || u.PasswordHash == "correct horse" || u.ID == "" {
		t.Fatalf("password was not hashed or no id was made: %+v", u)
	}
}

func TestNewAccountRejectsBadFields(t *testing.T) {
	cases := []struct{ email, username, password string }{
		{"", "admin", "correct horse"},
		{"not-an-email", "admin", "correct horse"},
		{"a@example.com", "ad", "correct horse"},
		{"a@example.com", "admin", "short"},
		{"a@example.com", "admin", strings.Repeat("x", 73)},
	}
	for _, c := range cases {
		if _, err := NewAccount(c.email, c.username, c.password); err == nil {
			t.Errorf("NewAccount(%q, %q, ...) accepted an invalid account", c.email, c.username)
		}
	}
}
