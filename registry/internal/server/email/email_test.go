package email

import (
	"errors"
	"net/smtp"
	"strings"
	"testing"
)

func TestCredentialsAreNeverSentInClearText(t *testing.T) {
	cases := []struct {
		name string
		tls  bool
		host string
		ok   bool
	}{
		{"remote over TLS", true, "smtp.example.com", true},
		{"remote without TLS", false, "smtp.example.com", false},
		{"localhost without TLS", false, "localhost", true},
		{"loopback IPv4 without TLS", false, "127.0.0.1", true},
		{"loopback IPv6 without TLS", false, "::1", true},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			err := credentialsAllowed(c.tls, c.host)
			if (err == nil) != c.ok {
				t.Fatalf("credentialsAllowed = %v, want ok=%v", err, c.ok)
			}
			_, _, startErr := (&loginAuth{"u", "p"}).Start(&smtp.ServerInfo{Name: c.host, TLS: c.tls})
			if (startErr == nil) != c.ok {
				t.Fatalf("loginAuth.Start = %v, want ok=%v", startErr, c.ok)
			}
			if !c.ok && !errors.Is(startErr, errNoTLS) {
				t.Fatalf("loginAuth.Start error = %v, want errNoTLS", startErr)
			}
		})
	}
}

func TestEmailBodiesEscapeUserValues(t *testing.T) {
	evil := `<a href="https://evil.example">Reset your password</a>`
	bodies := map[string]string{
		"verification": VerificationEmail(evil, "https://registry.example/verify?token=a&b=<x>"),
		"welcome":      WelcomeEmail(evil),
	}
	for name, body := range bodies {
		if strings.Contains(body, `<a href="https://evil.example">`) {
			t.Fatalf("%s email contains the attacker's raw link", name)
		}
		if !strings.Contains(body, "&lt;a href=&#34;https://evil.example&#34;&gt;") {
			t.Fatalf("%s email does not show the username as escaped text", name)
		}
	}
	if !strings.Contains(bodies["verification"], "token=a&amp;b=&lt;x&gt;") {
		t.Fatal("verification link is not escaped")
	}
}

// A server's reply can echo the address in another case from the one stored
// (legacy rows were not lowercased), so the redaction must ignore case.
func TestRedactRecipientIgnoresCase(t *testing.T) {
	err := redactRecipient(errors.New("550 5.1.1 <eyad@corp.com>: recipient rejected"), "Eyad@Corp.com")
	if msg := err.Error(); strings.Contains(strings.ToLower(msg), "eyad@corp.com") {
		t.Errorf("address survived redaction: %q", msg)
	}
	if got := err.Error(); got != "550 5.1.1 <<recipient>>: recipient rejected" {
		t.Errorf("redacted message = %q", got)
	}
}

func TestRedactRecipientLeavesOtherErrorsAlone(t *testing.T) {
	orig := errors.New("421 service not available")
	if got := redactRecipient(orig, "a@b.example"); got != orig {
		t.Errorf("unrelated error was rewritten: %v", got)
	}
	if got := redactRecipient(nil, "a@b.example"); got != nil {
		t.Errorf("nil error became %v", got)
	}
}
