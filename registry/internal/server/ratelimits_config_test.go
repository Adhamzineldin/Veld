package server

import (
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
)

// A negative rate limit stops the server from starting, before it touches the
// database: it would refuse every request of that kind.
func TestNewRefusesNegativeRateLimits(t *testing.T) {
	_, err := New(Config{
		JWTSecret:  "0123456789abcdef",
		RateLimits: ratelimit.Limits{LoginFailures: -1},
	})
	if err == nil || !strings.Contains(err.Error(), "login_failures_per_account") {
		t.Fatalf("New = %v, want an error naming login_failures_per_account", err)
	}
}
