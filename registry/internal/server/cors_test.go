package server

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func corsServer(t *testing.T, origins ...string) http.Handler {
	t.Helper()
	p, err := newCORSPolicy(origins)
	if err != nil {
		t.Fatalf("newCORSPolicy(%v): %v", origins, err)
	}
	return p.wrap(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))
}

func doCORS(h http.Handler, method, origin string) *httptest.ResponseRecorder {
	req := httptest.NewRequest(method, "/api/v1/stats", nil)
	if origin != "" {
		req.Header.Set("Origin", origin)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	return rec
}

func TestNoAllowListMeansNoCORSHeaderAtAll(t *testing.T) {
	h := corsServer(t)
	for _, origin := range []string{"", "https://evil.example", "https://registry.example.com"} {
		rec := doCORS(h, http.MethodGet, origin)
		if got := rec.Header().Get("Access-Control-Allow-Origin"); got != "" {
			t.Errorf("origin %q: Access-Control-Allow-Origin = %q, want none", origin, got)
		}
	}
}

func TestAllowedOriginGetsItsOwnHeaderAndOthersDoNot(t *testing.T) {
	h := corsServer(t, "https://ui.example.com:8443")
	rec := doCORS(h, http.MethodGet, "https://ui.example.com:8443")
	if got := rec.Header().Get("Access-Control-Allow-Origin"); got != "https://ui.example.com:8443" {
		t.Errorf("allowed origin: ACAO = %q", got)
	}
	if got := rec.Header().Get("Vary"); got != "Origin" {
		t.Errorf("Vary = %q, want Origin", got)
	}
	for _, origin := range []string{"https://ui.example.com", "https://evil.example", "http://ui.example.com:8443"} {
		if got := doCORS(h, http.MethodGet, origin).Header().Get("Access-Control-Allow-Origin"); got != "" {
			t.Errorf("origin %q: ACAO = %q, want none", origin, got)
		}
	}
}

func TestPreflightFromAllowedOriginIsAnsweredWithCORSHeaders(t *testing.T) {
	h := corsServer(t, "https://ui.example.com")
	rec := doCORS(h, http.MethodOptions, "https://ui.example.com")
	if rec.Code != http.StatusNoContent {
		t.Errorf("preflight status = %d, want 204", rec.Code)
	}
	if got := rec.Header().Get("Access-Control-Allow-Origin"); got != "https://ui.example.com" {
		t.Errorf("preflight ACAO = %q", got)
	}
	if got := rec.Header().Get("Access-Control-Allow-Headers"); got != "Authorization,Content-Type" {
		t.Errorf("preflight Allow-Headers = %q", got)
	}
}

func TestPreflightFromOtherOriginGetsNoCORSHeaders(t *testing.T) {
	h := corsServer(t, "https://ui.example.com")
	rec := doCORS(h, http.MethodOptions, "https://evil.example")
	if rec.Code != http.StatusNoContent {
		t.Errorf("preflight status = %d, want 204", rec.Code)
	}
	for _, name := range []string{"Access-Control-Allow-Origin", "Access-Control-Allow-Methods", "Access-Control-Allow-Headers"} {
		if got := rec.Header().Get(name); got != "" {
			t.Errorf("%s = %q, want none", name, got)
		}
	}
}

func TestWildcardAndMalformedOriginsAreRejectedAtStartup(t *testing.T) {
	bad := []string{
		"*", "https://*.example.com", "https://ui.*.example.com", "https://*", "https://ui.example.com/", "https://ui.example.com/app", "https://ui.example.com?x=1",
		"ftp://ui.example.com", "ui.example.com", "https://", "https://user@ui.example.com", "null",
	}
	for _, origin := range bad {
		if _, err := newCORSPolicy([]string{origin}); err == nil {
			t.Errorf("origin %q was accepted", origin)
		}
	}
}

func TestOriginsAreNormalisedToSchemeAndHost(t *testing.T) {
	h := corsServer(t, " HTTPS://UI.Example.com ")
	if got := doCORS(h, http.MethodGet, "https://ui.example.com").Header().Get("Access-Control-Allow-Origin"); got != "https://ui.example.com" {
		t.Errorf("normalised origin not matched: ACAO = %q", got)
	}
}

func TestNewRejectsAWildcardBeforeTouchingTheDatabase(t *testing.T) {
	_, err := New(Config{
		DSN:                "postgres://invalid.invalid/none",
		JWTSecret:          "0123456789abcdef",
		StoragePath:        t.TempDir(),
		CORSAllowedOrigins: []string{"*"},
	})
	if err == nil {
		t.Fatal("New accepted a wildcard CORS origin")
	}
}

// Browsers leave the default port out of the Origin header, so an entry that
// spells it out must be stored without it or it would never match.
func TestDefaultPortIsDroppedFromOrigin(t *testing.T) {
	h := corsServer(t, "https://ui.example.com:443", "http://ui.example.com:80")
	for _, origin := range []string{"https://ui.example.com", "http://ui.example.com"} {
		if got := doCORS(h, http.MethodGet, origin).Header().Get("Access-Control-Allow-Origin"); got != origin {
			t.Errorf("origin %q: ACAO = %q, want it allowed", origin, got)
		}
	}
}

func TestNonDefaultPortIsKept(t *testing.T) {
	h := corsServer(t, "https://ui.example.com:80", "http://ui.example.com:443")
	for _, origin := range []string{"https://ui.example.com", "http://ui.example.com"} {
		if got := doCORS(h, http.MethodGet, origin).Header().Get("Access-Control-Allow-Origin"); got != "" {
			t.Errorf("origin %q: ACAO = %q, want none", origin, got)
		}
	}
	for _, origin := range []string{"https://ui.example.com:80", "http://ui.example.com:443"} {
		if got := doCORS(h, http.MethodGet, origin).Header().Get("Access-Control-Allow-Origin"); got != origin {
			t.Errorf("origin %q: ACAO = %q, want it allowed", origin, got)
		}
	}
}

func TestIPv6DefaultPortKeepsBrackets(t *testing.T) {
	h := corsServer(t, "https://[::1]:443")
	if got := doCORS(h, http.MethodGet, "https://[::1]").Header().Get("Access-Control-Allow-Origin"); got != "https://[::1]" {
		t.Errorf("IPv6 origin: ACAO = %q, want https://[::1]", got)
	}
}

// The browser UI changes organizations and packages with PATCH, so an allowed
// origin's preflight must list it, and a cross-origin page must be allowed to
// read Retry-After (on a 429) and X-Request-ID.
func TestAllowedOriginMayUsePatchAndReadRetryAfterAndRequestID(t *testing.T) {
	h := corsServer(t, "https://ui.example.com")
	rec := doCORS(h, http.MethodOptions, "https://ui.example.com")
	methods := rec.Header().Get("Access-Control-Allow-Methods")
	for _, m := range []string{"GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"} {
		if !strings.Contains(","+methods+",", ","+m+",") {
			t.Errorf("Allow-Methods %q lacks %s", methods, m)
		}
	}
	exposed := rec.Header().Get("Access-Control-Expose-Headers")
	for _, name := range []string{"Retry-After", "X-Request-ID"} {
		if !strings.Contains(exposed, name) {
			t.Errorf("Expose-Headers %q lacks %s", exposed, name)
		}
	}
	other := doCORS(h, http.MethodOptions, "https://evil.example")
	if got := other.Header().Get("Access-Control-Expose-Headers"); got != "" {
		t.Errorf("a disallowed origin got Expose-Headers %q", got)
	}
}
