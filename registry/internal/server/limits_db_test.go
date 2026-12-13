package server_test

import (
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// A configured limit is enforced on the publish route, and each refusal keeps
// its status: 400 for an oversized upload, 422 for a package that is refused
// by its contents.
func TestPublishEnforcesConfiguredLimits(t *testing.T) {
	cases := []struct {
		name   string
		limits handlers.Limits
		status int
		msg    string
	}{
		{"upload", handlers.Limits{UploadBytes: 100, UnpackedBytes: 1 << 20, Files: 1000}, http.StatusBadRequest, "upload limit"},
		{"files", handlers.Limits{UploadBytes: 1 << 20, UnpackedBytes: 1 << 20, Files: 1}, http.StatusUnprocessableEntity, "too many entries"},
		{"unpacked", handlers.Limits{UploadBytes: 1 << 20, UnpackedBytes: 10, Files: 1000}, http.StatusUnprocessableEntity, "size limit"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			e := servertest.Database(t)
			e.StartWith(func(c *server.Config) { c.Limits = tc.limits })
			owner := e.Register("owner@example.com", "owner", "correct horse battery")
			e.CreateOrg(owner, "acme")
			data := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")
			r, err := e.Publish(owner, "acme", "lib", "1.0.0", data)
			if err != nil {
				t.Fatal(err)
			}
			if r.Status != tc.status || !strings.Contains(string(r.Body), tc.msg) {
				t.Fatalf("status %d body %s; want %d containing %q", r.Status, r.Body, tc.status, tc.msg)
			}
		})
	}
}
