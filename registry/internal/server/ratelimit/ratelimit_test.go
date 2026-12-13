package ratelimit

import (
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
