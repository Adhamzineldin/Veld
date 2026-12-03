package handlers

import (
	"strings"
	"testing"
)

func TestValidateNewOrg(t *testing.T) {
	cases := []struct {
		name string
		body createOrgBody
		ok   bool
	}{
		{"plain", createOrgBody{Name: "acme"}, true},
		{"digits and hyphen", createOrgBody{Name: "acme-2"}, true},
		{"single hyphen", createOrgBody{Name: "-"}, false},
		{"leading hyphen", createOrgBody{Name: "-acme"}, false},
		{"uppercase", createOrgBody{Name: "Acme"}, false},
		{"too long", createOrgBody{Name: strings.Repeat("a", 65)}, false},
		{"64 characters", createOrgBody{Name: strings.Repeat("a", 64)}, true},
		{"reserved", createOrgBody{Name: "veld"}, false},
		{"reserved admin", createOrgBody{Name: "admin"}, false},
		{"long display name", createOrgBody{Name: "acme", DisplayName: strings.Repeat("x", 101)}, false},
		{"long description", createOrgBody{Name: "acme", Description: strings.Repeat("x", 2001)}, false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			if err := validateNewOrg(c.body); (err == nil) != c.ok {
				t.Fatalf("validateNewOrg = %v, want ok=%v", err, c.ok)
			}
			// Every org that can be created must be able to publish.
			if c.ok && ValidateNames(c.body.Name, "pkg", "1.0.0") != nil {
				t.Fatalf("org %q is accepted but cannot publish", c.body.Name)
			}
		})
	}
}
