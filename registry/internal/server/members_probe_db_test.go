package server_test

import (
	"net/http"
	"testing"
)

// A caller who may not manage members gets the same refusal for an unknown
// username and for a known one, so the endpoint does not reveal accounts.
func TestNonManagerCannotProbeUsernames(t *testing.T) {
	e, s := setupAcme(t)
	for _, caller := range []string{"carol", "dave"} {
		for _, target := range []string{"nobody", "dave", "bob"} {
			r, err := e.Do(http.MethodPost, "/api/v1/orgs/acme/members", s[caller].Token,
				map[string]string{"username": target, "role": "member"})
			if err != nil {
				t.Fatal(err)
			}
			if r.Status != http.StatusForbidden {
				t.Fatalf("%s adds %s: status %d, want 403", caller, target, r.Status)
			}
		}
	}
}
