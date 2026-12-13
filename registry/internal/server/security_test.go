package server

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

// serveWithBase runs a request through the server's real handler chain, with
// only the public base URL set, so no database is needed.
func serveWithBase(t *testing.T, baseURL string) *httptest.ResponseRecorder {
	t.Helper()
	s := &Server{cfg: Config{BaseURL: baseURL}, mux: http.NewServeMux(), reqLog: discardRequests()}
	s.mux.HandleFunc("GET /probe", func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusOK)
	})
	rec := httptest.NewRecorder()
	s.Handler().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/probe", nil))
	return rec
}

func TestSecurityHeadersAreSetOnEveryResponse(t *testing.T) {
	rec := serveWithBase(t, "http://localhost:8080")
	want := map[string]string{
		"Content-Security-Policy": "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; " +
			"img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
		"X-Content-Type-Options": "nosniff",
		"Referrer-Policy":        "no-referrer",
	}
	for name, value := range want {
		if got := rec.Header().Get(name); got != value {
			t.Errorf("%s = %q, want %q", name, got, value)
		}
	}
}

func TestHSTSIsSentOnlyForAnHTTPSBaseURL(t *testing.T) {
	if got := serveWithBase(t, "https://registry.example.com").Header().Get("Strict-Transport-Security"); got != "max-age=31536000" {
		t.Errorf("https base URL: HSTS = %q", got)
	}
	for _, base := range []string{"http://localhost:8080", "", "HTTP://x"} {
		if got := serveWithBase(t, base).Header().Get("Strict-Transport-Security"); got != "" {
			t.Errorf("base %q: HSTS = %q, want none", base, got)
		}
	}
}

func TestIsHTTPS(t *testing.T) {
	cases := map[string]bool{
		"https://registry.example.com": true,
		"HTTPS://registry.example.com": true,
		"http://registry.example.com":  false,
		"":                             false,
		"registry.example.com":         false,
	}
	for in, want := range cases {
		if got := isHTTPS(in); got != want {
			t.Errorf("isHTTPS(%q) = %v, want %v", in, got, want)
		}
	}
}
