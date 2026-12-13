// Package ratelimit counts attempts per key over sliding windows. State lives
// in memory, so each server instance limits on its own. The clock is injected,
// which lets tests move time forward without waiting.
package ratelimit

import (
	"sync"
	"time"
)

// Rule allows at most Limit events per key in any Window.
type Rule struct {
	Limit  int
	Window time.Duration
}

// sweepEvery is how often Limiter drops keys whose events have all expired.
const sweepEvery = time.Minute

type entry struct {
	hits   []time.Time
	window time.Duration
}

// Limiter is safe for concurrent use.
type Limiter struct {
	mu      sync.Mutex
	now     func() time.Time
	entries map[string]*entry
	sweptAt time.Time
}

// New returns a Limiter reading time from now; nil means the wall clock.
func New(now func() time.Time) *Limiter {
	if now == nil {
		now = time.Now
	}
	return &Limiter{now: now, entries: map[string]*entry{}, sweptAt: now()}
}

// Allow records one attempt under key when r still permits it. A refused
// attempt is not recorded; the duration says when the next one would be
// allowed.
func (l *Limiter) Allow(key string, r Rule) (bool, time.Duration) {
	l.mu.Lock()
	defer l.mu.Unlock()
	now := l.now()
	l.sweep(now)
	e := l.live(key, now, r)
	if wait, blocked := e.blockedFor(now, r); blocked {
		return false, wait
	}
	e.hits = append(e.hits, now)
	return true, 0
}

// Blocked reports whether key has used up r, without recording anything. It
// is the check before a credential is tried; Fail records the wrong ones.
func (l *Limiter) Blocked(key string, r Rule) (bool, time.Duration) {
	l.mu.Lock()
	defer l.mu.Unlock()
	now := l.now()
	l.sweep(now)
	wait, blocked := l.live(key, now, r).blockedFor(now, r)
	return blocked, wait
}

// Fail records one failed attempt under key.
func (l *Limiter) Fail(key string, r Rule) {
	l.mu.Lock()
	defer l.mu.Unlock()
	now := l.now()
	l.sweep(now)
	e := l.live(key, now, r)
	e.hits = append(e.hits, now)
}

// live returns key's entry with the events outside r's window dropped.
func (l *Limiter) live(key string, now time.Time, r Rule) *entry {
	e, ok := l.entries[key]
	if !ok {
		e = &entry{}
		l.entries[key] = e
	}
	e.window = r.Window
	e.prune(now)
	return e
}

// prune drops the events that have left the window.
func (e *entry) prune(now time.Time) {
	cutoff := now.Add(-e.window)
	i := 0
	for i < len(e.hits) && !e.hits[i].After(cutoff) {
		i++
	}
	e.hits = e.hits[i:]
}

// blockedFor reports whether r is used up, and when its oldest event leaves
// the window, which is when the next attempt is allowed.
func (e *entry) blockedFor(now time.Time, r Rule) (time.Duration, bool) {
	if r.Limit <= 0 {
		return 0, true // a rule that allows nothing is always used up
	}
	if len(e.hits) < r.Limit {
		return 0, false
	}
	return e.hits[len(e.hits)-r.Limit].Add(r.Window).Sub(now), true
}

// sweep forgets keys with no events left, so memory follows the active keys.
func (l *Limiter) sweep(now time.Time) {
	if now.Sub(l.sweptAt) < sweepEvery {
		return
	}
	l.sweptAt = now
	for key, e := range l.entries {
		e.prune(now)
		if len(e.hits) == 0 {
			delete(l.entries, key)
		}
	}
}
