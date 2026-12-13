package handlers

import (
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/clientip"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
)

// testThrottle is a throttle with the default limits and no trusted proxies.
func testThrottle() *Throttle {
	return &Throttle{
		Limiter: ratelimit.New(nil),
		Limits:  ratelimit.Limits{}.WithDefaults(),
		Clients: &clientip.Resolver{},
	}
}

func TestTakeRefusesWithRetryAfter(t *testing.T) {
	th := testThrottle()
	rule := ratelimit.Rule{Limit: 1, Window: time.Hour}
	if !th.take(httptest.NewRecorder(), "k", rule) {
		t.Fatal("first attempt refused")
	}
	w := httptest.NewRecorder()
	if th.take(w, "k", rule) {
		t.Fatal("second attempt allowed")
	}
	if w.Code != http.StatusTooManyRequests {
		t.Fatalf("status %d, want 429", w.Code)
	}
	if got := w.Header().Get("Retry-After"); got != "3600" {
		t.Fatalf("Retry-After = %q, want 3600", got)
	}
}

func TestLockedAndFailCountFailuresOnly(t *testing.T) {
	th := testThrottle()
	rule := ratelimit.Rule{Limit: 2, Window: time.Minute}
	if th.locked(httptest.NewRecorder(), "acct", rule) {
		t.Fatal("locked before any failure")
	}
	th.fail("acct", rule)
	th.fail("acct", rule)
	w := httptest.NewRecorder()
	if !th.locked(w, "acct", rule) || w.Code != http.StatusTooManyRequests {
		t.Fatalf("not locked after two failures (status %d)", w.Code)
	}
}
