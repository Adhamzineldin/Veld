package auth

import (
	"errors"
	"net/http"
	"strings"
)

// SetSessionCookie writes the session cookie with maxAge seconds to live
// (a negative maxAge clears it). It is Secure whenever the registry is served
// over https (baseURL, or this request), so the browser never sends the
// session over plain http. Logout and the clearing of a stale cookie share it,
// so both send the same attributes.
func SetSessionCookie(w http.ResponseWriter, r *http.Request, baseURL, value string, maxAge int) {
	http.SetCookie(w, &http.Cookie{
		Name:     SessionCookie,
		Value:    value,
		MaxAge:   maxAge,
		Path:     "/",
		HttpOnly: true,
		Secure:   r.TLS != nil || strings.HasPrefix(strings.ToLower(baseURL), "https://"),
		SameSite: http.SameSiteLaxMode,
	})
}

// staleCookie reports whether err is the failure of a session cookie that no
// longer works (expired, revoked or ended), as opposed to a bearer credential
// or a server error.
func staleCookie(r *http.Request, err error) bool {
	if r.Header.Get("Authorization") != "" || !errors.Is(err, ErrStaleSession) {
		return false
	}
	_, cerr := r.Cookie(SessionCookie)
	return cerr == nil
}
