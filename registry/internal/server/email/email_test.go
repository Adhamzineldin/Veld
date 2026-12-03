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
