package handlers

import (
	"crypto/tls"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestSessionCookieFlags(t *testing.T) {
	cases := []struct {
		name       string
		baseURL    string
		tls        bool
		wantSecure bool
	}{
		{"plain http dev server", "http://localhost:8080", false, false},
		{"https public URL behind a proxy", "https://registry.example", false, true},
		{"request over TLS", "", true, true},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			h := &AuthHandler{BaseURL: c.baseURL}
			r := httptest.NewRequest(http.MethodPost, "/api/v1/auth/logout", nil)
			if c.tls {
				r.TLS = &tls.ConnectionState{}
			}
			for _, op := range []string{"login", "logout"} {
				rec := httptest.NewRecorder()
				if op == "login" {
					h.setSessionCookie(rec, r, "jwt")
				} else {
					h.Logout(rec, r)
				}
				cookies := rec.Result().Cookies()
				if len(cookies) != 1 {
					t.Fatalf("%s: %d cookies", op, len(cookies))
				}
				ck := cookies[0]
				if ck.Secure != c.wantSecure || !ck.HttpOnly || ck.SameSite != http.SameSiteLaxMode {
					t.Fatalf("%s: Secure=%v HttpOnly=%v SameSite=%v, want Secure=%v HttpOnly SameSite=Lax",
						op, ck.Secure, ck.HttpOnly, ck.SameSite, c.wantSecure)
				}
			}
		})
	}
}
