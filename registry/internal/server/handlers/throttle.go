package handlers

import (
	"math"
	"net/http"
	"net/netip"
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
	return scope + "|" + bucketOf(t.Clients.Client(r))
}

// bucketOf maps a client address to its rate-limit bucket. An IPv6 client owns
// a whole /64, so the prefix is the bucket; rotating addresses inside it must
// not give a fresh allowance. IPv4 and unparsable values are kept as they are.
func bucketOf(addr string) string {
	a, err := netip.ParseAddr(addr)
	if err != nil || !a.Is6() || a.Is4In6() {
		return addr
	}
	return netip.PrefixFrom(a, 64).Masked().String()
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

// attempt is one try at a credential, counted before the credential is checked.
// Counting first is what makes the failure limits hold under parallel
// requests: N requests at once cannot all pass a check that none has counted.
// The count stays only for a wrong credential; every other outcome gives the
// reservation back through settle.
type attempt struct {
	t   *Throttle
	key string
	id  uint64
}

// begin counts one attempt under key. When rule is already used up it writes
// the 429 response and returns nil.
func (t *Throttle) begin(w http.ResponseWriter, key string, rule ratelimit.Rule) *attempt {
	id, ok, wait := t.Limiter.Reserve(key, rule)
	if !ok {
		refuse(w, wait)
		return nil
	}
	return &attempt{t: t, key: key, id: id}
}

// settle gives the reservation back unless failed is true. Handlers defer
// `defer a.settle(&failed)` and set failed just before they answer 401, so no
// early return (a 400, a 500, a success) can leak a counted attempt.
func (a *attempt) settle(failed *bool) {
	if !*failed {
		a.t.Limiter.Refund(a.key, a.id)
	}
}

// refuse answers 429 with Retry-After in whole seconds, at least one.
func refuse(w http.ResponseWriter, wait time.Duration) {
	secs := max(int(math.Ceil(wait.Seconds())), 1)
	w.Header().Set("Retry-After", strconv.Itoa(secs))
	jsonError(w, "too many attempts; try again later", http.StatusTooManyRequests)
}
