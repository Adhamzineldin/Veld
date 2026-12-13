package server

import (
	"net/http"
	"testing"
)

func TestEveryAPIAnswerIsNoStoreExceptDownloads(t *testing.T) {
	s := testAPIServer()
	for _, c := range []struct{ method, path string }{
		{"GET", "/api/v1/stats"}, {"POST", "/api/v1/stats"}, {"GET", "/api/v1/unknown"},
		{"POST", "/api/v1/auth/login"}, {"GET", "/api/v1/packages/a/b/9.9.9/download"},
	} {
		if got := doReq(s, c.method, c.path).Header().Get("Cache-Control"); got != "no-store" {
			t.Errorf("%s %s: Cache-Control %q, want no-store", c.method, c.path, got)
		}
	}
	rec := doReq(s, http.MethodGet, "/api/v1/packages/a/b/1.0.0/download")
	if rec.Code != http.StatusOK || rec.Header().Get("Cache-Control") != "public, max-age=60" {
		t.Errorf("download: %d Cache-Control %q, want its own header kept", rec.Code, rec.Header().Get("Cache-Control"))
	}
}
