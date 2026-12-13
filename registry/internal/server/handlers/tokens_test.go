package handlers

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

func createTokenRequest(body string, user *models.User, parent *models.Token) *http.Request {
	req := httptest.NewRequest(http.MethodPost, "/api/v1/tokens", strings.NewReader(body))
	ctx := context.WithValue(req.Context(), serverauth.ContextUser, user)
	if parent != nil {
		ctx = context.WithValue(ctx, serverauth.ContextToken, parent)
	}
	return req.WithContext(ctx)
}

// The handler is driven with a nil DB: a request from an API token for a
// token stronger than itself must be refused before any database access.
func TestCreateTokenRefusesAStrongerChildBeforeDatabase(t *testing.T) {
	h := &AuthHandler{Throttle: testThrottle()}
	user := &models.User{ID: "u1"}
	soon := time.Now().UTC().Add(24 * time.Hour)
	readWrite := &models.Token{ID: "t1", Scopes: []string{"read", "write"}}
	bound := &models.Token{ID: "t2", Scopes: []string{"admin"}, OrgID: "org-a"}
	expiring := &models.Token{ID: "t3", Scopes: []string{"admin"}, ExpiresAt: &soon}
	cases := []struct {
		name   string
		parent *models.Token
		body   string
		want   int
	}{
		{"scope the parent lacks", readWrite, `{"name":"x","scopes":["delete"]}`, http.StatusForbidden},
		{"admin from a non-admin parent", readWrite, `{"name":"x","scopes":["admin"]}`, http.StatusForbidden},
		{"another organization", bound, `{"name":"x","scopes":["read"],"org_id":"org-b"}`, http.StatusForbidden},
		{"expires after the parent", expiring, `{"name":"x","scopes":["read"],"expires_days":30}`, http.StatusForbidden},
		{"unknown scope", expiring, `{"name":"x","scopes":["root"]}`, http.StatusBadRequest},
		{"negative expiry", expiring, `{"name":"x","expires_days":-1}`, http.StatusBadRequest},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			rec := httptest.NewRecorder()
			h.CreateToken(rec, createTokenRequest(c.body, user, c.parent))
			if rec.Code != c.want {
				t.Fatalf("status %d, want %d: %s", rec.Code, c.want, rec.Body.String())
			}
		})
	}
}
