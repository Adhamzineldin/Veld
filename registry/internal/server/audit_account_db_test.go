package server_test

import (
	"encoding/json"
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// accountAudit returns the actions of the account-level rows (no org) of one
// action prefix, with their detail, oldest first.
func accountAudit(t *testing.T, e *servertest.Env, actor, like string) (actions []string, details []string) {
	t.Helper()
	rows, err := e.DB().Query(`SELECT action, detail::text FROM audit_events
		WHERE actor_id=$1 AND org_id IS NULL AND action LIKE $2 ORDER BY id`, actor, like)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	for rows.Next() {
		var a, d string
		if err := rows.Scan(&a, &d); err != nil {
			t.Fatal(err)
		}
		actions, details = append(actions, a), append(details, d)
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	return actions, details
}

// A password change and a logout-everywhere are audited on the account, with
// no org and the number of sessions they ended. A refused change records
// nothing, and no row holds a password or a hash.
func TestPasswordChangeAndLogoutAllAreAudited(t *testing.T) {
	e := servertest.New(t)
	const old, fresh = "correct horse battery", "new horse staple battery"
	here := e.Register("acct@example.com", "acct", old)
	e.Login("acct@example.com", old)
	e.Login("acct@example.com", old)

	expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", here.Token,
		map[string]string{"current_password": "wrong password", "new_password": fresh}, http.StatusUnauthorized)
	if a, _ := accountAudit(t, e, here.UserID, "password.%"); len(a) != 0 {
		t.Fatalf("a refused change recorded %v", a)
	}

	expectStatus(t, e, http.MethodPost, "/api/v1/auth/change-password", here.Token,
		map[string]string{"current_password": old, "new_password": fresh}, http.StatusOK)
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/logout-all", here.Token, nil, http.StatusOK)

	actions, details := accountAudit(t, e, here.UserID, "%")
	want := []string{"password.change", "session.logout_all"}
	if strings.Join(actions, ",") != strings.Join(want, ",") {
		t.Fatalf("actions = %v, want %v", actions, want)
	}
	for i, wantEnded := range []float64{2, 1} { // the two other logins, then the kept session
		var d map[string]any
		if err := json.Unmarshal([]byte(details[i]), &d); err != nil || d["sessions_ended"] != wantEnded || len(d) != 1 {
			t.Fatalf("%s detail = %s, want sessions_ended %v only", actions[i], details[i], wantEnded)
		}
		if strings.Contains(details[i], fresh) || strings.Contains(details[i], "$2a$") {
			t.Fatalf("%s detail holds a password or hash: %s", actions[i], details[i])
		}
	}
}
