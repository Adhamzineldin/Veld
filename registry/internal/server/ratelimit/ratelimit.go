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

// hit is one recorded event. The id lets a reservation be given back exactly.
type hit struct {
	at time.Time
	id uint64
}

type entry struct {
	hits   []hit
	window time.Duration
}

// Limiter is safe for concurrent use.
type Limiter struct {
	mu      sync.Mutex
	now     func() time.Time
	entries map[string]*entry
	sweptAt time.Time
	nextID  uint64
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
	_, ok, wait := l.Reserve(key, r)
	return ok, wait
}

// Reserve is Allow that also returns the id of the recorded attempt, so the
// caller can give it back with Refund once the attempt turned out to be fine.
// Counting before the work and refunding after it keeps parallel requests from
// all passing a check that none of them has counted yet.
func (l *Limiter) Reserve(key string, r Rule) (id uint64, ok bool, wait time.Duration) {
	l.mu.Lock()
	defer l.mu.Unlock()
	now := l.now()
	l.sweep(now)
	e := l.live(key, now, r)
	if wait, blocked := e.blockedFor(now, r); blocked {
		return 0, false, wait
	}
	return l.record(e, now), true, 0
}

// Refund removes the attempt Reserve recorded under id. An unknown, expired or
// already refunded id changes nothing.
func (l *Limiter) Refund(key string, id uint64) {
	l.mu.Lock()
	defer l.mu.Unlock()
	e, ok := l.entries[key]
	if !ok {
		return
	}
	for i, h := range e.hits {
		if h.id == id {
			e.hits = append(e.hits[:i:i], e.hits[i+1:]...)
			return
		}
	}
}

// record appends an event at now to e and returns its id. The caller holds l.mu.
func (l *Limiter) record(e *entry, now time.Time) uint64 {
	l.nextID++
	e.hits = append(e.hits, hit{at: now, id: l.nextID})
	return l.nextID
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
	l.record(l.live(key, now, r), now)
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
	for i < len(e.hits) && !e.hits[i].at.After(cutoff) {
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
	return e.hits[len(e.hits)-r.Limit].at.Add(r.Window).Sub(now), true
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
