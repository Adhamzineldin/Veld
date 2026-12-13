package server

import (
	"testing"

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
