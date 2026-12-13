package auth

import (
	"context"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

type contextKey string

const (
	ContextUser    contextKey = "user"
	ContextToken   contextKey = "token"
	ContextSession contextKey = "session"
)

// SessionCookie is the browser session cookie name.
const SessionCookie = "veld_session"

// Store is what authentication reads from the database.
type Store interface {
	GetUserByID(id string) (*models.User, error)
	GetTokenByHash(hash string) (*models.Token, error)
	TouchToken(id string)
	// SessionActive reports whether session id belongs to userID, is not
	// revoked and has not expired at now.
	SessionActive(id, userID string, now time.Time) (bool, error)
}

// Requirement is what a route demands from its caller. Routes declare it in
// one table (server.registerRoutes), which makes that table the API's
// authorization matrix.
type Requirement struct {
	// Optional lets anonymous callers through; handlers then decide what an
	// anonymous caller may see. A presented but invalid credential is still
	// rejected.
	Optional bool
	// SessionOnly refuses API tokens: only an interactive login may call.
	SessionOnly bool
	// Scope is the scope an API token must hold ("" = any valid token).
	Scope Scope
}

// Authentication errors, matched with errors.Is.
var (
	ErrUnauthenticated   = errors.New("unauthenticated")
	ErrInsufficientScope = errors.New("token lacks the required scope")
	ErrSessionRequired   = errors.New("this action requires an interactive login, not an API token")
	ErrSessionEnded      = errors.New("the login session has ended")
	// ErrStaleSession marks a session credential that can never work again:
	// expired, revoked, ended or naming a user that is gone. It is not set for
	// a server error, so a database outage never clears anybody's cookie.
	ErrStaleSession = errors.New("the session credential is stale")
)

// caller is who a request acts as: a user, and either an API token or the
// login session the request was made with.
type caller struct {
	user    *models.User
	token   *models.Token
	session string
}

// Authenticator turns request credentials into a user and an optional token.
type Authenticator struct {
	store  Store
	secret string
	now    func() time.Time
	// BaseURL is the registry's public URL; an https one makes the cookie Secure
	// when a stale cookie is cleared.
	BaseURL string
}

// NewAuthenticator builds an Authenticator over store, verifying JWTs with secret.
func NewAuthenticator(store Store, secret string) *Authenticator {
	return &Authenticator{store: store, secret: secret, now: time.Now}
}

// Require returns middleware that enforces req before calling the handler.
func (a *Authenticator) Require(req Requirement) func(http.Handler) http.Handler {
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			c, err := a.authenticate(r)
			if err != nil && req.Optional && staleCookie(r, err) {
				// An ended session cookie on a route that does not need a login is
				// an anonymous visitor; the cookie is cleared so it is not sent again.
				SetSessionCookie(w, r, a.BaseURL, "", -1)
				c, err = caller{}, nil
			}
			if err == nil {
				err = authorize(req, c.user, c.token)
			}
			if err != nil {
				writeAuthError(w, err)
				return
			}
			ctx := r.Context()
			if c.user != nil {
				ctx = context.WithValue(ctx, ContextUser, c.user)
			}
			if c.token != nil {
				ctx = context.WithValue(ctx, ContextToken, c.token)
				a.store.TouchToken(c.token.ID)
			}
			if c.session != "" {
				ctx = context.WithValue(ctx, ContextSession, c.session)
			}
			next.ServeHTTP(w, r.WithContext(ctx))
		})
	}
}

// authorize checks an authenticated (or anonymous) caller against req.
func authorize(req Requirement, user *models.User, tok *models.Token) error {
	switch {
	case user == nil && req.Optional:
		return nil
	case user == nil:
		return ErrUnauthenticated
	case tok == nil: // interactive session: holds every scope
		return nil
	case req.SessionOnly:
		return ErrSessionRequired
	case req.Scope != "" && !grants(tok.Scopes, req.Scope):
		return ErrInsufficientScope
	}
	return nil
}

// authenticate resolves the request's credential. No credential gives
// (nil, nil, nil); an invalid credential is always an error, so a bad token
// is never silently treated as anonymous.
func (a *Authenticator) authenticate(r *http.Request) (caller, error) {
	credential := credentialOf(r)
	switch {
	case credential == "":
		return caller{}, nil
	case strings.HasPrefix(credential, tokenPrefix):
		return a.fromAPIToken(credential)
	default:
		return a.fromSession(credential)
	}
}

// credentialOf returns the request's bearer credential, or the session
// cookie's value. It is "" when the request carries none. A malformed
// Authorization header yields a value that fails verification.
func credentialOf(r *http.Request) string {
	if header := r.Header.Get("Authorization"); header != "" {
		credential, ok := strings.CutPrefix(header, "Bearer ")
		if !ok || credential == "" {
			return "malformed"
		}
		return credential
	}
	if cookie, err := r.Cookie(SessionCookie); err == nil {
		return cookie.Value
	}
	return ""
}

// SessionIDFromRequest returns the login session the request's JWT names, if
// the JWT is valid. Logout uses it; it never fails a request.
func SessionIDFromRequest(r *http.Request, secret string) string {
	credential := credentialOf(r)
	if credential == "" || strings.HasPrefix(credential, tokenPrefix) {
		return ""
	}
	claims, err := VerifyJWT(credential, secret, PurposeSession)
	if err != nil {
		return ""
	}
	return claims.Sid
}

// fromSession accepts a session JWT only while its login session is live.
func (a *Authenticator) fromSession(jwt string) (caller, error) {
	claims, err := VerifyJWT(jwt, a.secret, PurposeSession)
	if err != nil {
		return caller{}, errors.Join(ErrUnauthenticated, ErrStaleSession, err)
	}
	active, err := a.store.SessionActive(claims.Sid, claims.Sub, a.now())
	if err != nil {
		return caller{}, errors.Join(ErrUnauthenticated, err)
	}
	if !active {
		return caller{}, errors.Join(ErrUnauthenticated, ErrSessionEnded, ErrStaleSession)
	}
	user, err := a.store.GetUserByID(claims.Sub)
	if err != nil {
		return caller{}, errors.Join(ErrUnauthenticated, err)
	}
	if user == nil { // the account is gone: this cookie can never work again
		return caller{}, errors.Join(ErrUnauthenticated, ErrStaleSession)
	}
	return caller{user: user, session: claims.Sid}, nil
}

func (a *Authenticator) fromAPIToken(plain string) (caller, error) {
	tok, err := a.store.GetTokenByHash(HashToken(plain))
	if err != nil || tok == nil {
		return caller{}, ErrUnauthenticated
	}
	if tok.ExpiresAt != nil && !a.now().Before(*tok.ExpiresAt) {
		return caller{}, errors.Join(ErrUnauthenticated, ErrTokenExpired)
	}
	user, err := a.user(tok.UserID)
	if err != nil {
		return caller{}, err
	}
	return caller{user: user, token: tok}, nil
}

func (a *Authenticator) user(id string) (*models.User, error) {
	u, err := a.store.GetUserByID(id)
	if err != nil || u == nil {
		return nil, ErrUnauthenticated
	}
	return u, nil
}

func writeAuthError(w http.ResponseWriter, err error) {
	status, msg := http.StatusUnauthorized, "unauthorized"
	switch {
	case errors.Is(err, ErrInsufficientScope):
		status, msg = http.StatusForbidden, ErrInsufficientScope.Error()
	case errors.Is(err, ErrSessionRequired):
		status, msg = http.StatusForbidden, ErrSessionRequired.Error()
	}
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_, _ = w.Write([]byte(`{"error":"` + msg + `"}`)) // the client has gone if this fails; nothing to recover
}

// GetUser extracts the authenticated user from context (nil when anonymous).
func GetUser(r *http.Request) *models.User {
	u, _ := r.Context().Value(ContextUser).(*models.User)
	return u
}

// GetToken extracts the API token from context (nil for sessions).
func GetToken(r *http.Request) *models.Token {
	t, _ := r.Context().Value(ContextToken).(*models.Token)
	return t
}

// TokenAllowsOrg reports whether the request's credential may act on orgID.
// Sessions and unbound tokens may; an org-bound token only on its own org.
func TokenAllowsOrg(r *http.Request, orgID string) bool {
	tok := GetToken(r)
	return tok == nil || tok.OrgID == "" || tok.OrgID == orgID
}

// TokenHasScope reports whether the request's credential holds scope.
// Sessions hold every scope; an API token only the scopes it was minted with.
// Handlers call it as a second check behind the route-level Requirement.
func TokenHasScope(r *http.Request, scope Scope) bool {
	tok := GetToken(r)
	return tok == nil || grants(tok.Scopes, scope)
}

// GetSessionID returns the login session the request was made with ("" for
// API tokens and anonymous requests).
func GetSessionID(r *http.Request) string {
	s, _ := r.Context().Value(ContextSession).(string)
	return s
}
