package server_test

import (
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// The public statistics count public packages and their versions only, for
// every caller.
func TestStatsCountPublicPackagesOnly(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "pub", "1.0.0")
	e.PublishOK(owner, "acme", "priv", "1.0.0")
	e.PublishOK(owner, "acme", "priv", "1.1.0")
	e.SetVisibility("acme", "pub", "public")
	e.SetVisibility("acme", "priv", "private")

	for _, token := range []string{"", owner.Token} {
		r, err := e.Do("GET", "/api/v1/stats", token, nil)
		if err != nil {
			t.Fatal(err)
		}
		var s struct{ Packages, Versions int }
		r.JSON(t, &s)
		if s.Packages != 1 || s.Versions != 1 {
			t.Fatalf("token %q: stats %s, want 1 package and 1 version", token, r.Body)
		}
	}
}
