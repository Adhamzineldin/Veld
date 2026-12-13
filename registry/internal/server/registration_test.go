package server

import (
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
)

// A bad registration setting stops the server before it touches the database.
func TestNewRejectsBadRegistrationSettings(t *testing.T) {
	for _, reg := range []handlers.Registration{
		{Mode: handlers.RegistrationDomain},
		{Mode: "sometimes"},
	} {
		_, err := New(Config{JWTSecret: "0123456789abcdef", Registration: reg})
		if err == nil {
			t.Errorf("registration %+v: want a start-up error", reg)
		}
	}
}

// Domain mode without email set up stops the server before it touches the
// database, with a message that names the settings to fix; with email set up
// the mode is accepted by the start-up checks.
func TestNewRefusesDomainModeWithoutEmail(t *testing.T) {
	reg := handlers.Registration{Mode: handlers.RegistrationDomain, Domains: []string{"acme.com"}}
	_, err := New(Config{JWTSecret: "0123456789abcdef", Registration: reg})
	if err == nil || !strings.Contains(err.Error(), "SMTP_HOST") {
		t.Fatalf("domain mode without SMTP: err = %v, want a message naming SMTP_HOST", err)
	}
	// A half-configured SMTP (no sender) is not email set up either.
	_, err = New(Config{JWTSecret: "0123456789abcdef", Registration: reg, Email: email.Config{Host: "smtp.test"}})
	if err == nil || !strings.Contains(err.Error(), "SMTP_HOST") {
		t.Fatalf("domain mode with a host but no sender: err = %v", err)
	}
}
