package server

import (
	"fmt"
	"net/http"
	"net/url"
	"strings"
)

// corsPolicy decides which browser origins may call the API from another site.
// By default no origin is allowed, so the API is same-origin only: no
// Access-Control-Allow-Origin header is sent at all.
type corsPolicy struct {
	allowed map[string]bool // normalised origins, e.g. "https://ui.example.com"
}

// newCORSPolicy checks every configured origin and returns the policy. An
// origin must be exactly scheme://host[:port], with no path, query, user
// information or wildcard.
func newCORSPolicy(origins []string) (corsPolicy, error) {
	p := corsPolicy{allowed: make(map[string]bool, len(origins))}
	for _, raw := range origins {
		origin, err := normaliseOrigin(raw)
		if err != nil {
			return corsPolicy{}, fmt.Errorf("CORS_ALLOWED_ORIGINS: %q: %w", raw, err)
		}
		p.allowed[origin] = true
	}
	return p, nil
}

func normaliseOrigin(raw string) (string, error) {
	u, err := url.Parse(strings.TrimSpace(raw))
	if err != nil {
		return "", fmt.Errorf("not a URL")
	}
	scheme := strings.ToLower(u.Scheme)
	if scheme != "http" && scheme != "https" {
		return "", fmt.Errorf("scheme must be http or https")
	}
	if u.Host == "" || u.User != nil || u.RawQuery != "" || u.Fragment != "" {
		return "", fmt.Errorf("must be scheme://host[:port] with nothing else")
	}
	if u.Path != "" {
		return "", fmt.Errorf("must not have a path")
	}
	if strings.Contains(u.Host, "*") {
		return "", fmt.Errorf("wildcards are not supported: list each origin exactly")
	}
	return scheme + "://" + canonicalHost(scheme, strings.ToLower(u.Host)), nil
}

// canonicalHost drops the port when it is the default for the scheme, and a
// bare trailing colon. Browsers send neither in the Origin header, so an entry
// that kept them would never match. Trimming the suffix leaves IPv6 brackets alone.
func canonicalHost(scheme, host string) string {
	defaultPort := ":443"
	if scheme == "http" {
		defaultPort = ":80"
	}
	return strings.TrimSuffix(strings.TrimSuffix(host, defaultPort), ":")
}

// wrap adds the CORS headers for an allowed origin and answers preflight
// (OPTIONS) requests. Other origins get no CORS headers, so the browser blocks
// their cross-site reads.
func (p corsPolicy) wrap(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Add("Vary", "Origin")
		if origin := r.Header.Get("Origin"); origin != "" && p.allowed[origin] {
			h.Set("Access-Control-Allow-Origin", origin)
			h.Set("Access-Control-Allow-Methods", "GET,POST,PUT,PATCH,DELETE,OPTIONS")
			h.Set("Access-Control-Expose-Headers", "Retry-After,X-Request-ID")
			h.Set("Access-Control-Allow-Headers", "Authorization,Content-Type")
		}
		if r.Method == http.MethodOptions {
			w.WriteHeader(http.StatusNoContent)
			return
		}
		next.ServeHTTP(w, r)
	})
}
