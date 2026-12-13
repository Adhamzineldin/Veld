package auth

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// fakeStore is an in-memory Store.
type fakeStore struct {
	users    map[string]*models.User
	tokens   map[string]*models.Token // by hash
	sessions map[string]string        // live session ID -> user ID
}

func (f *fakeStore) GetUserByID(id string) (*models.User, error) { return f.users[id], nil }
func (f *fakeStore) GetTokenByHash(h string) (*models.Token, error) {
	return f.tokens[h], nil
}
func (f *fakeStore) TouchToken(string) {}

func (f *fakeStore) SessionActive(id, userID string, _ time.Time) (bool, error) {
	return f.sessions[id] == userID && userID != "", nil
}

// fixture holds credentials of every kind the authorization matrix covers.
type fixture struct {
	authn                                       *Authenticator
	session, secondFactor                       string
	readTok, writeTok, deleteTok, adminTok, old string
}

func newFixture(t *testing.T) fixture {
	t.Helper()
	store := &fakeStore{
		users:    map[string]*models.User{"u1": {ID: "u1"}},
		tokens:   map[string]*models.Token{},
		sessions: map[string]string{"s1": "u1"},
	}
	now := time.Date(2026, 11, 16, 12, 0, 0, 0, time.UTC)
	past := now.Add(-time.Hour)
	addToken := func(scopes []string, expires *time.Time) string {
		plain, hash, err := GenerateToken()
		if err != nil {
			t.Fatal(err)
		}
		store.tokens[hash] = &models.Token{ID: hash[:8], UserID: "u1", Scopes: scopes, ExpiresAt: expires}
		return plain
	}
	session, err := IssueJWT("u1", "s1", PurposeSession, testSecret, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	secondFactor, err := IssueJWT("u1", "", PurposeSecondFactor, testSecret, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	authn := NewAuthenticator(store, testSecret)
	authn.now = func() time.Time { return now }
	return fixture{
		authn:        authn,
		session:      session,
		secondFactor: secondFactor,
		readTok:      addToken([]string{"read"}, nil),
		writeTok:     addToken([]string{"write"}, nil),
		deleteTok:    addToken([]string{"delete"}, nil),
		adminTok:     addToken([]string{"admin"}, nil),
		old:          addToken([]string{"admin"}, &past),
	}
}

func call(t *testing.T, a *Authenticator, req Requirement, credential string, cookie bool) int {
	t.Helper()
	h := a.Require(req)(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { w.WriteHeader(http.StatusOK) }))
	r := httptest.NewRequest(http.MethodGet, "/", nil)
	switch {
	case credential != "" && cookie:
		r.AddCookie(&http.Cookie{Name: SessionCookie, Value: credential})
	case credential != "":
		r.Header.Set("Authorization", "Bearer "+credential)
	}
	w := httptest.NewRecorder()
	h.ServeHTTP(w, r)
	return w.Code
}

// TestAuthorizationMatrix pins who may call routes of each requirement kind.
func TestAuthorizationMatrix(t *testing.T) {
	f := newFixture(t)
	public := Requirement{Optional: true}
	anyCaller := Requirement{}
	sessionOnly := Requirement{SessionOnly: true}
	write := Requirement{Scope: ScopeWrite}
	del := Requirement{Scope: ScopeDelete}
	admin := Requirement{Scope: ScopeAdmin}

	cases := []struct {
		name       string
		req        Requirement
		credential string
		cookie     bool
		want       int
	}{
		{"anonymous on public", public, "", false, 200},
		{"anonymous on protected", anyCaller, "", false, 401},
		{"invalid token on public is still rejected", public, "vtk_not-a-real-token", false, 401},
		{"session header", anyCaller, f.session, false, 200},
		{"session cookie", anyCaller, f.session, true, 200},
		{"second-factor token as bearer (F-REG-01)", anyCaller, f.secondFactor, false, 401},
		{"second-factor token as cookie (F-REG-01)", anyCaller, f.secondFactor, true, 401},
		{"session on session-only", sessionOnly, f.session, false, 200},
		{"admin token on session-only (TOTP setup)", sessionOnly, f.adminTok, false, 403},
		{"read token on write (F-REG-03)", write, f.readTok, false, 403},
		{"write token on write", write, f.writeTok, false, 200},
		{"write token on delete", del, f.writeTok, false, 403},
		{"read token on delete (F-REG-03)", del, f.readTok, false, 403},
		{"delete token on delete", del, f.deleteTok, false, 200},
		{"admin token on delete", del, f.adminTok, false, 200},
		{"write token on admin", admin, f.writeTok, false, 403},
		{"admin token on admin", admin, f.adminTok, false, 200},
		{"session on admin", admin, f.session, false, 200},
		{"expired token (F-REG-05)", anyCaller, f.old, false, 401},
		{"expired token on public", public, f.old, false, 401},
		{"malformed bearer", anyCaller, "garbage", false, 401},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := call(t, f.authn, tc.req, tc.credential, tc.cookie); got != tc.want {
				t.Fatalf("status = %d, want %d", got, tc.want)
			}
		})
	}
}

func TestTokenAllowsOrg(t *testing.T) {
	cases := []struct {
		name string
		tok  *models.Token
		want bool
	}{
		{"session", nil, true},
		{"unbound token", &models.Token{}, true},
		{"token bound to this org", &models.Token{OrgID: "org1"}, true},
		{"token bound to another org", &models.Token{OrgID: "org2"}, false},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			r := httptest.NewRequest(http.MethodPost, "/", nil)
			if tc.tok != nil {
				r = r.WithContext(contextWithToken(r, tc.tok))
			}
			if got := TokenAllowsOrg(r, "org1"); got != tc.want {
				t.Fatalf("TokenAllowsOrg = %v, want %v", got, tc.want)
			}
		})
	}
}

func contextWithToken(r *http.Request, tok *models.Token) context.Context {
	return context.WithValue(r.Context(), ContextToken, tok)
}
