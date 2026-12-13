package server_test

import (
	"net/http"
	"sync"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// burst sends n requests at once and counts the answers by status.
func burst(t *testing.T, n int, send func() (servertest.Response, error)) map[int]int {
	t.Helper()
	var (
		wg     sync.WaitGroup
		mu     sync.Mutex
		counts = map[int]int{}
	)
	start := make(chan struct{})
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			<-start
			r, err := send()
			if err != nil {
				t.Error(err)
				return
			}
			mu.Lock()
			counts[r.Status]++
			mu.Unlock()
		}()
	}
	close(start)
	wg.Wait()
	return counts
}

// Failure limits hold under parallel requests: a burst cannot try more codes
// than the limit allows, because every attempt is counted before it is checked.
func TestParallelWrongCodesCannotExceedTheTwoFactorLimit(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{TwoFactorFailures: 5})
	_, _, _, _ = twoFactorAccount(t, e, "par2fa")
	partial := partialLogin(t, e, "par2fa@example.com", replayPW)
	got := burst(t, 50, func() (servertest.Response, error) {
		return e.Do(http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{"partial": partial, "code": "000000"})
	})
	if got[http.StatusUnauthorized] > 5 || got[http.StatusUnauthorized]+got[http.StatusTooManyRequests] != 50 {
		t.Fatalf("50 parallel wrong codes: %v; want at most 5 tried (401) and the rest 429", got)
	}
}

func TestParallelWrongPasswordsCannotExceedTheLoginLimit(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{LoginPerIP: 1000, LoginFailures: 5})
	e.Register("parpw@example.com", "parpw", replayPW)
	got := burst(t, 40, func() (servertest.Response, error) {
		return e.Do(http.MethodPost, "/api/v1/auth/login", "", map[string]string{"email": "parpw@example.com", "password": "wrong password"})
	})
	if got[http.StatusUnauthorized] > 5 || got[http.StatusUnauthorized]+got[http.StatusTooManyRequests] != 40 {
		t.Fatalf("40 parallel wrong passwords: %v; want at most 5 tried (401) and the rest 429", got)
	}
}

func TestParallelWrongCurrentPasswordsCannotExceedTheLimit(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{LoginFailures: 5})
	s := e.Register("parcp@example.com", "parcp", replayPW)
	got := burst(t, 40, func() (servertest.Response, error) {
		return e.Do(http.MethodPost, "/api/v1/auth/change-password", s.Token,
			map[string]string{"current_password": "wrong password", "new_password": "new horse staple battery"})
	})
	if got[http.StatusUnauthorized] > 5 || got[http.StatusUnauthorized]+got[http.StatusTooManyRequests] != 40 {
		t.Fatalf("40 parallel wrong passwords at change-password: %v; want at most 5 tried and the rest 429", got)
	}
}

// A right answer is not counted as a failure: after four failures a success
// gets in and leaves the account one failure short of its lock.
func TestSuccessfulLoginGivesItsReservationBack(t *testing.T) {
	e := servertest.NewWithLimits(t, ratelimit.Limits{LoginPerIP: 1000, LoginFailures: 5})
	e.Register("refund@example.com", "refund", replayPW)
	bad := map[string]string{"email": "refund@example.com", "password": "wrong password"}
	good := map[string]string{"email": "refund@example.com", "password": replayPW}
	for i := 0; i < 4; i++ {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/login", "", bad, http.StatusUnauthorized)
	}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/login", "", good, http.StatusOK)
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/login", "", bad, http.StatusUnauthorized) // the fifth failure
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/login", "", good, http.StatusTooManyRequests)
}
