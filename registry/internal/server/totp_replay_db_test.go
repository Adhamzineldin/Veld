package server_test

import (
	"net/http"
	"testing"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

const replayPW = "correct horse battery"

// twoFactorAccount registers an account with 2FA already on (the secret is
// written directly) and returns the session, the secret and two codes of
// consecutive steps. The earlier code is c0, the later c1; both are valid
// now, and c1 is the later step, so spending c1 makes c0 a replay as well.
func twoFactorAccount(t *testing.T, e *servertest.Env, name string) (s servertest.Session, secret, c0, c1 string) {
	t.Helper()
	s = e.Register(name+"@example.com", name, replayPW)
	secret, err := serverauth.GenerateTOTPSecret()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := e.DB().Exec(`UPDATE users SET totp_enabled=true, totp_secret=$1 WHERE id=$2`, secret, s.UserID); err != nil {
		t.Fatal(err)
	}
	now := time.Now()
	if c0, err = serverauth.CodeAt(secret, now); err != nil {
		t.Fatal(err)
	}
	if c1, err = serverauth.CodeAt(secret, now.Add(30*time.Second)); err != nil {
		t.Fatal(err)
	}
	return s, secret, c0, c1
}

func spendAtLogin(t *testing.T, e *servertest.Env, name, code string, want int) {
	t.Helper()
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
		"partial": partialLogin(t, e, name+"@example.com", replayPW), "code": code,
	}, want)
}

func totpEnabled(t *testing.T, e *servertest.Env, userID string) bool {
	t.Helper()
	var on bool
	if err := e.DB().QueryRow(`SELECT totp_enabled FROM users WHERE id=$1`, userID).Scan(&on); err != nil {
		t.Fatal(err)
	}
	return on
}

// A code spent at sign-in is refused by change-password, and a code spent by
// change-password is refused at sign-in.
func TestChangePasswordSharesTheReplayRuleWithLogin(t *testing.T) {
	t.Run("spent at login", func(t *testing.T) {
		e := servertest.New(t)
		s, _, _, c1 := twoFactorAccount(t, e, "cpa")
		spendAtLogin(t, e, "cpa", c1, http.StatusOK)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, map[string]string{
			"current_password": replayPW, "new_password": "new horse staple battery", "current_code": c1,
		}, http.StatusUnauthorized)
	})
	t.Run("spent by change-password", func(t *testing.T) {
		e := servertest.New(t)
		s, _, _, c1 := twoFactorAccount(t, e, "cpb")
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", s.Token, map[string]string{
			"current_password": replayPW, "new_password": "new horse staple battery", "current_code": c1,
		}, http.StatusOK)
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
			"partial": partialLogin(t, e, "cpb@example.com", "new horse staple battery"), "code": c1,
		}, http.StatusUnauthorized)
	})
}

// Turning 2FA off needs the password and a current code.
func TestDisablingTwoFactorNeedsThePasswordAndACode(t *testing.T) {
	e := servertest.New(t)
	s, _, c0, _ := twoFactorAccount(t, e, "dis")
	const path = "/api/v1/auth/totp"

	expectStatus(t, e, http.MethodDelete, path, s.Token, map[string]string{"password": replayPW}, http.StatusBadRequest)
	expectStatus(t, e, http.MethodDelete, path, s.Token,
		map[string]string{"password": replayPW, "current_code": "000000"}, http.StatusUnauthorized)
	expectStatus(t, e, http.MethodDelete, path, s.Token,
		map[string]string{"password": "not the password", "current_code": c0}, http.StatusUnauthorized)
	if !totpEnabled(t, e, s.UserID) {
		t.Fatal("2FA went off without a password and a code")
	}
	expectStatus(t, e, http.MethodDelete, path, s.Token,
		map[string]string{"password": replayPW, "current_code": c0}, http.StatusOK)
	if totpEnabled(t, e, s.UserID) {
		t.Fatal("2FA stayed on after a correct password and code")
	}
}

// A code spent at sign-in cannot turn 2FA off.
func TestDisablingTwoFactorRefusesASpentCode(t *testing.T) {
	e := servertest.New(t)
	s, _, _, c1 := twoFactorAccount(t, e, "disr")
	spendAtLogin(t, e, "disr", c1, http.StatusOK)
	expectStatus(t, e, http.MethodDelete, "/api/v1/auth/totp", s.Token,
		map[string]string{"password": replayPW, "current_code": c1}, http.StatusUnauthorized)
	if !totpEnabled(t, e, s.UserID) {
		t.Fatal("a spent code turned 2FA off")
	}
}

// startReplacement begins enrolling a new authenticator and returns its
// secret and a valid code for it.
func startReplacement(t *testing.T, e *servertest.Env, s servertest.Session) (secret, code string) {
	t.Helper()
	var setup struct {
		Secret string `json:"secret"`
	}
	doOK(t, e, http.MethodPost, "/api/v1/auth/setup-totp", s.Token, map[string]string{"password": replayPW}).JSON(t, &setup)
	code, err := serverauth.CodeAt(setup.Secret, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	return setup.Secret, code
}

// Replacing an active second factor proves the old one with a code that has
// not been spent anywhere else.
func TestReplacingTwoFactorRefusesASpentCode(t *testing.T) {
	e := servertest.New(t)
	s, old, c0, c1 := twoFactorAccount(t, e, "rep")
	spendAtLogin(t, e, "rep", c1, http.StatusOK)
	newSecret, fresh := startReplacement(t, e, s)
	for _, spent := range []string{c1, c0} {
		expectStatus(t, e, http.MethodPost, "/api/v1/auth/confirm-totp", s.Token, map[string]string{
			"code": fresh, "password": replayPW, "current_code": spent,
		}, http.StatusUnauthorized)
	}
	var now string
	if err := e.DB().QueryRow(`SELECT totp_secret FROM users WHERE id=$1`, s.UserID).Scan(&now); err != nil {
		t.Fatal(err)
	}
	if now == newSecret || now != old {
		t.Fatal("the second factor was replaced with a spent code")
	}
}

// Replacing the factor with a valid password and current code works (the
// positive control of the refusals above).
func TestReplacingTwoFactorWithTheCurrentCodeWorks(t *testing.T) {
	e := servertest.New(t)
	s, secret, _, c1 := twoFactorAccount(t, e, "rep2")
	newSecret, fresh := startReplacement(t, e, s)
	body := map[string]string{"code": fresh, "password": replayPW, "current_code": c1}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/confirm-totp", s.Token, body, http.StatusOK)
	if newSecret == secret {
		t.Fatal("setup returned the old secret")
	}
}

// A partial sign-in token of an account whose 2FA was switched off does not
// touch the replay marker.
func TestTOTPLoginChecksTwoFactorIsOnBeforeSpendingACode(t *testing.T) {
	e := servertest.New(t)
	s, _, c0, _ := twoFactorAccount(t, e, "off")
	partial := partialLogin(t, e, "off@example.com", replayPW)
	if _, err := e.DB().Exec(`UPDATE users SET totp_enabled=false WHERE id=$1`, s.UserID); err != nil {
		t.Fatal(err)
	}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "",
		map[string]string{"partial": partial, "code": c0}, http.StatusUnauthorized)
	var last int64
	if err := e.DB().QueryRow(`SELECT totp_last_step FROM users WHERE id=$1`, s.UserID).Scan(&last); err != nil {
		t.Fatal(err)
	}
	if last != 0 {
		t.Fatalf("totp_last_step = %d, want 0: the step was spent for an account without 2FA", last)
	}
}

// Replacing the factor needs the right password and the right current code,
// and a refusal leaves the old factor in place.
func TestReplacingTwoFactorNeedsTheRightProof(t *testing.T) {
	e := servertest.New(t)
	s, old, c0, _ := twoFactorAccount(t, e, "rep3")
	_, fresh := startReplacement(t, e, s)
	const path = "/api/v1/auth/confirm-totp"
	for name, body := range map[string]map[string]string{
		"no proof":      {"code": fresh},
		"password only": {"code": fresh, "password": replayPW},
		"code only":     {"code": fresh, "current_code": c0},
	} {
		t.Run(name, func(t *testing.T) { expectStatus(t, e, http.MethodPost, path, s.Token, body, http.StatusBadRequest) })
	}
	expectStatus(t, e, http.MethodPost, path, s.Token,
		map[string]string{"code": fresh, "password": "not the password", "current_code": c0}, http.StatusUnauthorized)
	expectStatus(t, e, http.MethodPost, path, s.Token,
		map[string]string{"code": fresh, "password": replayPW, "current_code": "000000"}, http.StatusUnauthorized)
	if got := mustSecretOf(t, e, s.UserID); got != old {
		t.Fatal("a refused replacement changed the second factor")
	}
}

func mustSecretOf(t *testing.T, e *servertest.Env, userID string) string {
	t.Helper()
	var secret string
	if err := e.DB().QueryRow(`SELECT totp_secret FROM users WHERE id=$1`, userID).Scan(&secret); err != nil {
		t.Fatal(err)
	}
	return secret
}

// A sign-in finished with a second-factor code is a recorded session: it is
// accepted while the session lives and refused once the session is revoked.
func TestTOTPLoginCreatesARecordedSession(t *testing.T) {
	e := servertest.New(t)
	s, _, _, c1 := twoFactorAccount(t, e, "tsess")
	r, err := e.Do(http.MethodPost, "/api/v1/auth/totp-login", "", map[string]string{
		"partial": partialLogin(t, e, "tsess@example.com", replayPW), "code": c1,
	})
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("totp-login: status %d, err %v", r.Status, err)
	}
	var body struct {
		Token string `json:"token"`
	}
	r.JSON(t, &body)
	if got := meStatus(t, e, body.Token); got != http.StatusOK {
		t.Fatalf("the new session: status %d, want 200", got)
	}
	var n int
	if err := e.DB().QueryRow(`SELECT count(*) FROM sessions WHERE user_id=$1 AND revoked_at IS NULL`, s.UserID).Scan(&n); err != nil || n < 2 {
		t.Fatalf("live sessions = %d (%v), want the register session and the totp-login one", n, err)
	}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/logout", body.Token, nil, http.StatusOK)
	if got := meStatus(t, e, body.Token); got != http.StatusUnauthorized {
		t.Fatalf("after logout: status %d, want 401", got)
	}
}
