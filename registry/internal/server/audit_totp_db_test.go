package server_test

import (
	"encoding/json"
	"net/http"
	"strings"
	"testing"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// Enabling and disabling two-factor sign-in are audited on the account, with
// no org, and the audit detail never holds the secret or a code.
func TestTOTPEnableAndDisableAreAudited(t *testing.T) {
	e := servertest.New(t)
	const password = "correct horse battery"
	alice := e.Register("alice@example.com", "alice", password)

	r := doOK(t, e, http.MethodPost, "/api/v1/auth/setup-totp", alice.Token, map[string]string{"password": password})
	var setup struct {
		Secret string `json:"secret"`
	}
	r.JSON(t, &setup)
	code, err := serverauth.CurrentTOTP(setup.Secret)
	if err != nil {
		t.Fatal(err)
	}
	doOK(t, e, http.MethodPost, "/api/v1/auth/confirm-totp", alice.Token, map[string]string{"code": code, "password": password})
	// The confirming code is spent; the next step's code is also valid now.
	next, err := serverauth.CodeAt(setup.Secret, time.Now().Add(30*time.Second))
	if err != nil {
		t.Fatal(err)
	}
	doOK(t, e, http.MethodDelete, "/api/v1/auth/totp", alice.Token, map[string]string{"password": password, "current_code": next})
	// Disabling again changes nothing, so it records nothing (no code is needed once 2FA is off).
	doOK(t, e, http.MethodDelete, "/api/v1/auth/totp", alice.Token, map[string]string{"password": password})

	rows, err := e.DB().Query(`SELECT action, actor_id, org_id IS NULL, detail::text FROM audit_events
		WHERE action LIKE 'totp.%' ORDER BY id`)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	var got []string
	for rows.Next() {
		var action, actor, detail string
		var orgNull bool
		if err := rows.Scan(&action, &actor, &orgNull, &detail); err != nil {
			t.Fatal(err)
		}
		if actor != alice.UserID || !orgNull {
			t.Fatalf("%s by %s, org null %v; want alice and no org", action, actor, orgNull)
		}
		if strings.Contains(detail, setup.Secret) || strings.Contains(detail, code) {
			t.Fatalf("%s detail holds the secret or a code: %s", action, detail)
		}
		var d map[string]any
		if err := json.Unmarshal([]byte(detail), &d); err != nil || len(d) != 0 {
			t.Fatalf("%s detail = %s, want {}", action, detail)
		}
		got = append(got, action)
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	if strings.Join(got, ",") != "totp.enable,totp.disable" {
		t.Fatalf("totp audit rows = %v, want enable then disable", got)
	}
}

// doOK sends one request and fails the test unless it answers 2xx.
func doOK(t *testing.T, e *servertest.Env, method, path, token string, body any) servertest.Response {
	t.Helper()
	r, err := e.Do(method, path, token, body)
	if err != nil {
		t.Fatalf("%s %s: %v", method, path, err)
	}
	if r.Status < 200 || r.Status > 299 {
		t.Fatalf("%s %s: status %d", method, path, r.Status)
	}
	return r
}
