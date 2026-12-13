package handlers

import (
	"math"
	"net/http"
	"strconv"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/clientip"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
)

// Throttle applies the registry's rate limits. Attempts are keyed by client
// address or by account, and a refused request answers 429 with Retry-After.
type Throttle struct {
	Limiter *ratelimit.Limiter
	Limits  ratelimit.Limits
	Clients *clientip.Resolver
}

// clientKey names the bucket of one scope for the request's client address.
func (t *Throttle) clientKey(r *http.Request, scope string) string {
	return scope + "|" + t.Clients.Client(r)
}

// take records one attempt under key. When the rule is used up it writes the
// 429 response and returns false.
func (t *Throttle) take(w http.ResponseWriter, key string, rule ratelimit.Rule) bool {
	ok, wait := t.Limiter.Allow(key, rule)
	if !ok {
		refuse(w, wait)
	}
	return ok
}

// locked writes the 429 response and returns true when key has used up rule
// on failures. It records nothing.
func (t *Throttle) locked(w http.ResponseWriter, key string, rule ratelimit.Rule) bool {
	blocked, wait := t.Limiter.Blocked(key, rule)
	if blocked {
		refuse(w, wait)
	}
	return blocked
}

// fail records one failed credential under key.
func (t *Throttle) fail(key string, rule ratelimit.Rule) {
	t.Limiter.Fail(key, rule)
}

// refuse answers 429 with Retry-After in whole seconds, at least one.
func refuse(w http.ResponseWriter, wait time.Duration) {
	secs := max(int(math.Ceil(wait.Seconds())), 1)
	w.Header().Set("Retry-After", strconv.Itoa(secs))
	jsonError(w, "too many attempts; try again later", http.StatusTooManyRequests)
}
