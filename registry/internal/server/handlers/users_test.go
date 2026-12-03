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
