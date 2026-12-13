package server

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// testAPIServer is a Server with a few real-looking routes and the web
// fallback, enough to exercise the API fallback and the cache header.
func testAPIServer() *Server {
	s := &Server{cfg: Config{BaseURL: "http://localhost"}, mux: http.NewServeMux(), reqLog: newRequestLogger(&strings.Builder{})}
	s.mux.HandleFunc("GET /api/v1/stats", func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write([]byte(`{}`)) })
	s.mux.HandleFunc("POST /api/v1/auth/login", func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write([]byte(`{}`)) })
	s.mux.HandleFunc("DELETE /api/v1/auth/login", func(w http.ResponseWriter, _ *http.Request) {})
	s.mux.HandleFunc("GET /api/v1/packages/{org}/{name}/{version}/download", func(w http.ResponseWriter, r *http.Request) {
		if r.PathValue("version") == "9.9.9" {
			http.Error(w, "gone", http.StatusNotFound)
			return
		}
		w.Header().Set("Cache-Control", "public, max-age=60")
		_, _ = w.Write([]byte("tarball"))
	})
	s.registerAPIFallback()
	s.mux.HandleFunc("/", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "text/html")
		_, _ = w.Write([]byte("<html>ui</html>"))
	})
	return s
}

func doReq(s *Server, method, path string) *httptest.ResponseRecorder {
	rec := httptest.NewRecorder()
	s.Handler().ServeHTTP(rec, httptest.NewRequest(method, path, nil))
	return rec
}

func TestUnknownAPIPathAnswersJSON404(t *testing.T) {
	rec := doReq(testAPIServer(), http.MethodGet, "/api/v1/nothing/here")
	if rec.Code != http.StatusNotFound || !strings.HasPrefix(rec.Header().Get("Content-Type"), "application/json") {
		t.Fatalf("%d %q", rec.Code, rec.Header().Get("Content-Type"))
	}
	var body map[string]string
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil || body["error"] == "" {
		t.Fatalf("body %q: %v", rec.Body.String(), err)
	}
}

func TestWrongMethodOnAPIPathAnswersJSON405WithAllow(t *testing.T) {
	s := testAPIServer()
	rec := doReq(s, http.MethodGet, "/api/v1/auth/login")
	if rec.Code != http.StatusMethodNotAllowed || rec.Header().Get("Allow") != "DELETE, POST" {
		t.Fatalf("%d allow %q", rec.Code, rec.Header().Get("Allow"))
	}
	if !strings.HasPrefix(rec.Header().Get("Content-Type"), "application/json") || !strings.Contains(rec.Body.String(), `"error"`) {
		t.Fatalf("not JSON: %q %q", rec.Header().Get("Content-Type"), rec.Body.String())
	}
	rec = doReq(s, http.MethodPost, "/api/v1/stats")
	if rec.Code != http.StatusMethodNotAllowed || rec.Header().Get("Allow") != "GET, HEAD" {
		t.Fatalf("POST stats: %d allow %q", rec.Code, rec.Header().Get("Allow"))
	}
}

func TestNonAPIPathsStillServeTheWebUI(t *testing.T) {
	s := testAPIServer()
	for _, p := range []string{"/", "/packages/acme/lib", "/apix/v1", "/apifoo"} {
		rec := doReq(s, http.MethodGet, p)
		if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), "ui") {
			t.Errorf("%s: %d %q", p, rec.Code, rec.Body.String())
		}
		if rec.Header().Get("Cache-Control") == "no-store" {
			t.Errorf("%s: web page got no-store", p)
		}
	}
}

func TestBareAPIPathAnswersJSON404NoStore(t *testing.T) {
	s := testAPIServer()
	for _, m := range []string{http.MethodGet, http.MethodHead, http.MethodPost} {
		rec := doReq(s, m, "/api")
		if rec.Code != http.StatusNotFound || !strings.HasPrefix(rec.Header().Get("Content-Type"), "application/json") {
			t.Errorf("%s /api: %d %q, want JSON 404", m, rec.Code, rec.Header().Get("Content-Type"))
		}
		if rec.Header().Get("Cache-Control") != "no-store" {
			t.Errorf("%s /api: Cache-Control %q, want no-store", m, rec.Header().Get("Cache-Control"))
		}
		if loc := rec.Header().Get("Location"); loc != "" {
			t.Errorf("%s /api: redirected to %q", m, loc)
		}
	}
	if rec := doReq(s, http.MethodGet, "/api?x=1"); rec.Code != http.StatusNotFound {
		t.Errorf("/api?x=1: %d, want 404", rec.Code)
	}
}
