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

func TestAttemptsCountUntilSettledOK(t *testing.T) {
	th := testThrottle()
	rule := ratelimit.Rule{Limit: 2, Window: time.Minute}
	failed := true
	for i := 0; i < 2; i++ {
		a := th.begin(httptest.NewRecorder(), "acct", rule)
		if a == nil {
			t.Fatalf("attempt %d refused before the limit", i+1)
		}
		a.settle(&failed) // a failed attempt stays counted
	}
	w := httptest.NewRecorder()
	if th.begin(w, "acct", rule) != nil || w.Code != http.StatusTooManyRequests {
		t.Fatalf("not refused after two failures (status %d)", w.Code)
	}
	if w.Header().Get("Retry-After") == "" {
		t.Fatal("429 without Retry-After")
	}
}

func TestSettledOKAttemptIsGivenBack(t *testing.T) {
	th := testThrottle()
	rule := ratelimit.Rule{Limit: 1, Window: time.Minute}
	for i := 0; i < 3; i++ {
		a := th.begin(httptest.NewRecorder(), "acct", rule)
		if a == nil {
			t.Fatalf("attempt %d refused although the earlier ones succeeded", i+1)
		}
		failed := false
		a.settle(&failed)
	}
}

// An IPv6 client holds a whole /64, so its limit is shared by the prefix.
func TestClientKeySharesAnIPv6Prefix(t *testing.T) {
	th := testThrottle()
	key := func(addr string) string {
		r := httptest.NewRequest(http.MethodPost, "/", nil)
		r.RemoteAddr = addr
		return th.clientKey(r, "register")
	}
	if key("[2001:db8:1:2::1]:1000") != key("[2001:db8:1:2:ffff::9]:2000") {
		t.Fatal("two addresses of one /64 got different buckets")
	}
	if key("[2001:db8:1:2::1]:1000") == key("[2001:db8:1:3::1]:1000") {
		t.Fatal("two different /64 prefixes share a bucket")
	}
	if key("192.0.2.1:1") == key("192.0.2.2:1") {
		t.Fatal("two IPv4 addresses share a bucket")
	}
	if key("[::ffff:192.0.2.1]:1") != key("192.0.2.1:1") {
		t.Fatal("an IPv4-mapped address must key like the IPv4 address")
	}
}
