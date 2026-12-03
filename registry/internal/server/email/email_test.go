package email

import (
	"errors"
	"net/smtp"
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
