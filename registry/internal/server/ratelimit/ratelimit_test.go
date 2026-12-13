package ratelimit

import (
	"strings"
	"testing"
	"time"
)

// fakeClock is a clock tests move by hand.
type fakeClock struct{ t time.Time }

func (c *fakeClock) now() time.Time          { return c.t }
func (c *fakeClock) advance(d time.Duration) { c.t = c.t.Add(d) }

func newClock() (*fakeClock, *Limiter) {
	c := &fakeClock{t: time.Date(2026, 12, 13, 9, 0, 0, 0, time.UTC)}
	return c, New(c.now)
}

func TestAllowRefusesTheEventAfterTheLimit(t *testing.T) {
	_, l := newClock()
	r := Rule{Limit: 3, Window: time.Minute}
	for i := 0; i < 3; i++ {
		if ok, _ := l.Allow("ip", r); !ok {
			t.Fatalf("attempt %d refused, want allowed", i+1)
		}
	}
	ok, wait := l.Allow("ip", r)
	if ok {
		t.Fatal("fourth attempt allowed, want refused")
	}
	if wait != time.Minute {
		t.Fatalf("wait = %v, want 1m (the first event leaves the window)", wait)
	}
}

func TestAllowFreesOneSlotAsEventsExpire(t *testing.T) {
	c, l := newClock()
	r := Rule{Limit: 2, Window: time.Minute}
	l.Allow("ip", r) // t=0
	c.advance(20 * time.Second)
	l.Allow("ip", r) // t=20s
	if ok, _ := l.Allow("ip", r); ok {
		t.Fatal("third attempt inside the window allowed")
	}
	c.advance(41 * time.Second) // t=61s: the t=0 event has left the window
	if ok, _ := l.Allow("ip", r); !ok {
		t.Fatal("attempt after the first event expired refused")
	}
	if ok, _ := l.Allow("ip", r); ok {
		t.Fatal("the t=20s event still counts, so only one slot is free")
	}
}

func TestKeysAreCountedSeparately(t *testing.T) {
	_, l := newClock()
	r := Rule{Limit: 1, Window: time.Minute}
	l.Allow("a", r)
	if ok, _ := l.Allow("b", r); !ok {
		t.Fatal("key b refused because of key a")
	}
}

func TestFailuresBlockWithoutRecordingAttempts(t *testing.T) {
	c, l := newClock()
	r := Rule{Limit: 2, Window: FailureWindow}
	if blocked, _ := l.Blocked("acct", r); blocked {
		t.Fatal("blocked before any failure")
	}
	l.Fail("acct", r)
	l.Fail("acct", r)
	blocked, wait := l.Blocked("acct", r)
	if !blocked || wait != FailureWindow {
		t.Fatalf("Blocked = %v, %v; want true, %v", blocked, wait, FailureWindow)
	}
	c.advance(FailureWindow)
	if blocked, _ := l.Blocked("acct", r); blocked {
		t.Fatal("still blocked after the failure window passed")
	}
}

func TestZeroLimitAllowsNothing(t *testing.T) {
	_, l := newClock()
	if ok, _ := l.Allow("ip", Rule{Limit: 0, Window: time.Minute}); ok {
		t.Fatal("a rule with limit 0 allowed an attempt")
	}
}

func TestSweepForgetsExpiredKeys(t *testing.T) {
	c, l := newClock()
	l.Allow("old", Rule{Limit: 5, Window: time.Minute})
	c.advance(2 * sweepEvery)
	l.Allow("new", Rule{Limit: 5, Window: time.Minute})
	if _, ok := l.entries["old"]; ok {
		t.Fatal("expired key still held in memory")
	}
	if _, ok := l.entries["new"]; !ok {
		t.Fatal("active key was dropped")
	}
}

func TestLimitsDefaultsAndWindows(t *testing.T) {
	l := Limits{}.WithDefaults()
	cases := []struct {
		name  string
		rule  Rule
		limit int
		win   time.Duration
	}{
		{"login per IP", l.LoginIP(), 10, time.Minute},
		{"login failures", l.LoginFailed(), 5, FailureWindow},
		{"register per IP", l.RegisterIP(), 5, time.Hour},
		{"2FA failures", l.TwoFactorFailed(), 5, FailureWindow},
		{"tokens per account", l.TokensPerUser(), 20, time.Hour},
		{"publish per token", l.PublishRule(), 30, time.Hour},
	}
	for _, c := range cases {
		if c.rule.Limit != c.limit || c.rule.Window != c.win {
			t.Errorf("%s = %+v, want limit %d over %v", c.name, c.rule, c.limit, c.win)
		}
	}
	custom := Limits{LoginPerIP: 3}.WithDefaults()
	if custom.LoginPerIP != 3 || custom.PublishPerToken != DefaultPublishPerToken {
		t.Fatalf("WithDefaults = %+v; set counts must stay and zero counts take defaults", custom)
	}
}

func TestReserveCountsTheAttemptAtOnce(t *testing.T) {
	_, l := newClock()
	r := Rule{Limit: 2, Window: time.Minute}
	if _, ok, _ := l.Reserve("k", r); !ok {
		t.Fatal("first reservation refused")
	}
	if _, ok, _ := l.Reserve("k", r); !ok {
		t.Fatal("second reservation refused")
	}
	if _, ok, wait := l.Reserve("k", r); ok || wait <= 0 {
		t.Fatalf("third reservation ok=%v wait=%v, want refused with a wait", ok, wait)
	}
	if blocked, _ := l.Blocked("k", r); !blocked {
		t.Fatal("two reserved attempts do not block the key")
	}
}

func TestRefundGivesBackOnlyTheNamedReservation(t *testing.T) {
	c, l := newClock()
	r := Rule{Limit: 2, Window: time.Minute}
	first, _, _ := l.Reserve("k", r)
	c.advance(10 * time.Second)
	l.Reserve("k", r)
	l.Refund("k", first)
	if _, ok, _ := l.Reserve("k", r); !ok {
		t.Fatal("no slot after a refund")
	}
	if _, ok, _ := l.Reserve("k", r); ok {
		t.Fatal("a refund freed more than one slot")
	}
	l.Refund("k", first) // a second refund of the same id changes nothing
	if _, ok, _ := l.Reserve("k", r); ok {
		t.Fatal("refunding twice freed another slot")
	}
}

func TestRefundOfAnExpiredOrUnknownReservationIsHarmless(t *testing.T) {
	c, l := newClock()
	r := Rule{Limit: 1, Window: time.Minute}
	id, _, _ := l.Reserve("k", r)
	c.advance(2 * time.Minute)
	l.Refund("k", id)
	l.Refund("never-seen", 99)
	if _, ok, _ := l.Reserve("k", r); !ok {
		t.Fatal("key refused after its reservation expired")
	}
}

func TestValidateRejectsNegativeCounts(t *testing.T) {
	if err := (Limits{}).Validate(); err != nil {
		t.Fatalf("zero limits (defaults) rejected: %v", err)
	}
	if err := (Limits{LoginFailures: 3}).Validate(); err != nil {
		t.Fatalf("positive limits rejected: %v", err)
	}
	cases := map[string]Limits{
		"login_per_ip_per_minute":         {LoginPerIP: -1},
		"login_failures_per_account":      {LoginFailures: -1},
		"register_per_ip_per_hour":        {RegisterPerIP: -1},
		"two_factor_failures_per_account": {TwoFactorFailures: -1},
		"tokens_per_account_per_hour":     {TokensPerAccount: -1},
		"publish_per_token_per_hour":      {PublishPerToken: -1},
	}
	for key, l := range cases {
		err := l.Validate()
		if err == nil || !strings.Contains(err.Error(), key) {
			t.Fatalf("Validate(%s=-1) = %v, want an error naming the key", key, err)
		}
	}
}
