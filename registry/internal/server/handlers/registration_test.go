package handlers

import "testing"

func TestNewRegistrationModes(t *testing.T) {
	cases := []struct {
		mode    string
		domains []string
		want    Registration
		bad     bool
	}{
		{"", nil, Registration{Mode: RegistrationClosed}, false},
		{" OPEN ", nil, Registration{Mode: RegistrationOpen}, false},
		{"closed", []string{"acme.com"}, Registration{Mode: RegistrationClosed}, false},
		{"domain", []string{" @Acme.COM ", "", "eng.acme.com"}, Registration{Mode: RegistrationDomain, Domains: []string{"acme.com", "eng.acme.com"}}, false},
		{"domain", nil, Registration{}, true},
		{"domain", []string{" "}, Registration{}, true},
		{"domain", []string{"not a domain"}, Registration{}, true},
		{"sometimes", nil, Registration{}, true},
	}
	for _, c := range cases {
		got, err := NewRegistration(c.mode, c.domains)
		if c.bad {
			if err == nil {
				t.Errorf("NewRegistration(%q, %v): want an error", c.mode, c.domains)
			}
			continue
		}
		if err != nil || got.Mode != c.want.Mode || len(got.Domains) != len(c.want.Domains) {
			t.Fatalf("NewRegistration(%q, %v) = %+v, %v; want %+v", c.mode, c.domains, got, err, c.want)
		}
		for i := range got.Domains {
			if got.Domains[i] != c.want.Domains[i] {
				t.Fatalf("domains = %v, want %v", got.Domains, c.want.Domains)
			}
		}
	}
}

func TestRegistrationCheckMode(t *testing.T) {
	if err := (Registration{}).CheckMode(); err == nil {
		t.Fatal("the zero policy is closed and must refuse")
	}
	if err := (Registration{Mode: RegistrationOpen}).CheckMode(); err != nil {
		t.Fatalf("open: %v", err)
	}
	if err := (Registration{Mode: RegistrationDomain, Domains: []string{"acme.com"}}).CheckMode(); err != nil {
		t.Fatalf("domain: %v", err)
	}
}

func TestRegistrationCheckEmail(t *testing.T) {
	dom := Registration{Mode: RegistrationDomain, Domains: []string{"acme.com"}}
	if err := dom.CheckEmail("dev@acme.com"); err != nil {
		t.Fatalf("allowed domain refused: %v", err)
	}
	for _, bad := range []string{"dev@gmail.com", "dev@sub.acme.com", "dev@acme.com.evil.net", "acme.com"} {
		if err := dom.CheckEmail(bad); err == nil {
			t.Errorf("%s: want a refusal", bad)
		}
	}
	if err := (Registration{Mode: RegistrationOpen}).CheckEmail("dev@gmail.com"); err != nil {
		t.Fatalf("open mode checks no domain: %v", err)
	}
}
