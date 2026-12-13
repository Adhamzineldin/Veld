package server

import (
	"net/http"
	"strings"
)

// contentSecurityPolicy is sent with every response. The web UI loads only
// its own embedded scripts and styles, so no inline script can run.
const contentSecurityPolicy = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; " +
	"img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"

// hstsValue tells browsers to use HTTPS only for a year. It is sent only when
// the registry's public URL is HTTPS, so a plain-HTTP dev server is not pinned.
const hstsValue = "max-age=31536000"

// securityHeaders sets the browser hardening headers on every response.
// Strict-Transport-Security is added only when secureBaseURL is true.
func securityHeaders(secureBaseURL bool, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Set("Content-Security-Policy", contentSecurityPolicy)
		h.Set("X-Content-Type-Options", "nosniff")
		h.Set("Referrer-Policy", "no-referrer")
		if secureBaseURL {
			h.Set("Strict-Transport-Security", hstsValue)
		}
		next.ServeHTTP(w, r)
	})
}

// isHTTPS reports whether a public base URL uses the https scheme.
func isHTTPS(baseURL string) bool {
	return strings.HasPrefix(strings.ToLower(baseURL), "https://")
}
