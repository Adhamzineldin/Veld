package server

import (
	"net/http"
	"strings"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
)

// unverifiedMayWrite lists the write routes an account with an unverified
// address may still call in registration mode "domain": the ones that get the
// address verified or end or secure the login. Every other write needs a
// verified address. (Sign-in, sign-up, 2FA sign-in and verify-email read no
// credential, so the gate never sees them.)
var unverifiedMayWrite = map[string]bool{
	"POST /api/v1/auth/logout":              true,
	"POST /api/v1/auth/logout-all":          true,
	"POST /api/v1/auth/change-password":     true,
	"POST /api/v1/auth/resend-verification": true,
}

// isWriteRoute reports whether the route's method changes data.
func isWriteRoute(pattern string) bool {
	method, _, _ := strings.Cut(pattern, " ")
	return method != http.MethodGet && method != http.MethodHead && method != http.MethodOptions
}

// verifiedEmailRequired is the answer to a write by an unverified account.
const verifiedEmailRequired = "verify your email address first: this account is read-only until it is verified"

// requireVerifiedForWrites makes the route read-only for an account whose
// address is not verified: it answers 403 before the handler runs. It must sit
// behind the authentication middleware, which puts the user in the context.
// Anonymous callers pass; the route's own requirement decides about them.
func requireVerifiedForWrites(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if u := serverauth.GetUser(r); u != nil && !u.EmailVerified {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusForbidden)
			_, _ = w.Write([]byte(`{"error":"` + verifiedEmailRequired + `"}`)) // the client has gone if this fails
			return
		}
		next.ServeHTTP(w, r)
	})
}

// gateUnverified wraps h, a route that needs a credential, so that in
// registration mode "domain" an unverified account can only read and call the
// routes of unverifiedMayWrite. In the other modes it returns h unchanged.
func (s *Server) gateUnverified(pattern string, h http.Handler) http.Handler {
	if s.cfg.Registration.Mode != handlers.RegistrationDomain || !isWriteRoute(pattern) || unverifiedMayWrite[pattern] {
		return h
	}
	return requireVerifiedForWrites(h)
}
